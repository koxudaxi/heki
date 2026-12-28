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
            "heki.toml",
            "[lint]\ninline-suppressions = { deny = \"all\" }\n",
        )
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

    // Without a setting, only a comment that silences heki is denied, and a table decides by
    // itself.
    r.write(
        "app/work.py",
        "def f(a):\n    old = a  # type: ignore\n    typed = a  # type: ignore[arg-type]\n    width = a  # noqa: E501\n    mine = a  # heki: ignore[EFF101]\n    return old\n",
    );
    for (setting, denied) in [
        (None, &[5][..]),
        (Some("\"report\""), &[5]),
        (Some("\"allow\""), &[]),
        (Some("{ deny = \"all\" }"), &[3, 4, 5]),
        (Some("{ deny = [\"heki\"] }"), &[5]),
        (Some("{ deny = [\"type-checkers\"] }"), &[3]),
    ] {
        let config = setting.map(|to| format!("[lint]\ninline-suppressions = {to}\n"));
        r.write("heki.toml", &config.unwrap_or_default());
        let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", "concise"]);
        assert_eq!(code, i32::from(!denied.is_empty()), "{stdout}{stderr}");
        let lines: Vec<u32> = (stdout.lines())
            .map(|line| {
                assert!(line.contains(": inline-suppression [error]"), "{line}");
                line.split(':').nth(1).unwrap().parse().unwrap()
            })
            .collect();
        assert_eq!(lines, denied, "{setting:?}: {stdout}");
    }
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

    // Record a baseline for legacy without inline-suppressions enabled.
    let (code, _, stderr) = r.check(&[
        "--extend-select",
        "OPT101",
        "--baseline",
        "heki-baseline.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{stderr}");
    r.write(
        "heki.toml",
        "baseline = \"heki-baseline.toml\"\n\n[lint]\ninline-suppressions = { deny = \"all\" }\n",
    )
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
    assert_eq!(code, 1, "{stdout}{stderr}");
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
        stderr.contains("7 file(s) do not parse and fail the run (`fixtures/bad_1.py`, `fixtures/bad_2.py`, `fixtures/bad_3.py`, ...): fix them. `--show-parse-errors` lists each."),
        "{stderr}"
    );

    // `--show-parse-errors` expands every individual `invalid-syntax` diagnostic.
    let (code, stdout, stderr) = r.check(&["--output-format", "concise", "--show-parse-errors"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert_eq!(stdout.matches("invalid-syntax").count(), 7, "{stdout}");
    assert!(!stderr.contains("do not parse"), "{stderr}");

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
fn collapsed_syntax_errors_say_they_fail_the_run_and_link_their_page() {
    let r = Repo::new("syntax_collapse_fails");
    r.write("app.py", "def ok():\n    return 1\n");
    for i in 1..=6 {
        r.write(&format!("bad_{i}.py"), "def broken(:\n");
    }
    let (code, stdout, stderr) = r.check(&["--output-format", "full"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains("\n6 file(s) do not parse and fail the run (`bad_1.py`, `bad_2.py`, `bad_3.py`, ...): fix them. `--show-parse-errors` lists each.\n"),
        "{stderr}"
    );
    assert!(
        stderr.ends_with("configuration/#which-files-are-checked\n"),
        "{stderr}"
    );

    // A baseline that holds the six reports: they fail nothing.
    let (code, stdout, stderr) = r.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let (code, stdout, stderr) = r.check(&["--baseline", "b.toml", "--output-format", "full"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("fail the run"), "{stderr}");
}

#[test]
fn since_counts_only_the_withheld_reports_of_the_change() {
    let r = Repo::new("withheld_count");
    let possibly_blocking = "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)\n";
    r.init_git()
        .write("legacy.py", possibly_blocking)
        .write("app.py", "def ready():\n    return 1\n")
        .commit_all("initial");
    let formats = ["full", "concise", "json", "sarif", "github"];

    // The change has no withheld report: the one of the untouched file is not counted.
    r.write("app.py", "def ready():\n    return 2\n");
    for format in formats {
        let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", format]);
        assert_eq!(code, 0, "{format}: {stdout}{stderr}");
        assert!(!stderr.contains("Not shown:"), "{format}: {stderr}");
    }

    r.write("app.py", possibly_blocking);
    let note = "Not shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists those `HEAD` did not have).\n";
    for format in formats {
        let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", format]);
        assert_eq!(code, 0, "{format}: {stdout}{stderr}");
        assert!(stderr.ends_with(note), "{format}: {stderr}");
        assert!(!stdout.contains("Not shown:"), "{format}: {stdout}");
    }

    // One that was there before is not counted, also when the change has no report to compare.
    r.commit_all("possibly blocking");
    r.write(
        "app.py",
        &possibly_blocking.replace("    time", "    print(1)\n    time"),
    );
    let (_, _, stderr) = r.since_head(&[]);
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    let (code, stdout, stderr) = r.since_head(&["--heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    // Beside a report to compare, only the withheld ones the base did not have are counted.
    r.commit_all("log line");
    let two = format!(
        "{}\n\nasync def waits():\n    time.sleep(1)\n",
        possibly_blocking
    );
    r.write("app.py", &two);
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    let three = format!("{two}\n\nasync def delays(delay):\n    time.sleep(delay)\n");
    r.write("app.py", &three);
    let (_, _, stderr) = r.since_head(&[]);
    assert!(stderr.contains(note), "{stderr}");

    // A withheld report the baseline allows is not counted, and one it does not allow is, beside
    // a report to compare.
    let recorded = ["--select", "EFF", "--baseline", "b.toml"];
    let update = [&recorded[..], &["--heuristic", "--update-baseline"]].concat();
    let (code, _, stderr) = r.check(&update);
    assert_eq!(code, 0, "{stderr}");
    let (code, stdout, stderr) = r.since_head(&recorded);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    let four =
        three.replace("waits", "naps") + "\n\nasync def idles(delay):\n    time.sleep(delay)\n";
    r.write("app.py", &four);
    let (code, _, stderr) = r.since_head(&recorded);
    assert_eq!(code, 1, "{stderr}");
    assert!(stderr.contains(note), "{stderr}");
    r.write("app.py", &three);

    // Without `--since` a text run counts the whole project, and the other formats have no note.
    let (_, _, stderr) = r.check(&["--output-format", "concise"]);
    assert!(
        stderr.contains("Not shown: 3 heuristic report(s), which may be wrong about the code (`--heuristic` lists them)."),
        "{stderr}"
    );
    let (_, _, stderr) = r.check(&["--output-format", "github"]);
    assert!(!stderr.contains("Not shown:"), "{stderr}");
}

/// The count of the withheld reports is the count of those `--heuristic` lists: with a heki
/// configuration as without one, in a file the change leaves alone, and from the cache.
#[test]
fn since_counts_the_new_withheld_reports_of_a_configured_project() {
    let r = Repo::new("withheld_configured");
    let maybe = |name: &str| format!("async def {name}(delay):\n    time.sleep(delay)\n");
    let app = |functions: &str| format!("import time\n\n\n{functions}");
    let handler = "from waits import pause\n\n\nasync def handler(delay):\n    pause(delay)\n";
    let configured = "target-version = \"py312\"\n";
    r.init_git()
        .write("heki.toml", configured)
        .write("waits.py", "def pause(delay):\n    return delay\n")
        .write("api.py", handler)
        .write("app.py", &app(&maybe("old")))
        .commit_all("initial");
    let counts = |new: usize| {
        let note = format!(
            "Not shown: {new} heuristic report(s), which may be wrong about the code (`--heuristic` lists those `HEAD` did not have).\n"
        );
        // Without the cache, then with the entries this run writes, then from them.
        for run in [Repo::check, Repo::check_cached, Repo::check_cached] {
            let (code, stdout, stderr) =
                run(&r, &["--since", "HEAD", "--output-format", "concise"]);
            assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
            assert_eq!(stderr.contains(&note), new > 0, "{stderr}");
            assert_eq!(stderr.contains("Not shown:"), new > 0, "{stderr}");
        }
        let (_, stdout, _) = r.since_head(&["--heuristic"]);
        assert_eq!(stdout.lines().count(), new, "{stdout}");
    };
    // An edit of the function that has one adds none.
    r.write(
        "app.py",
        &app(&maybe("old").replace(":\n", ":\n    print(1)\n")),
    );
    counts(0);
    // A new one beside it.
    r.write(
        "app.py",
        &app(&format!("{}\n\n{}", maybe("old"), maybe("new"))),
    );
    counts(1);
    // One more in the handler of a file the change leaves alone, through the helper it edits.
    r.write(
        "waits.py",
        "import time\n\n\ndef pause(delay):\n    time.sleep(delay)\n",
    );
    counts(2);

    // Set, `lint.heuristic` is a choice, and so is the option of the command line.
    let quiet = |args: &[&str]| {
        let (code, stdout, stderr) = r.since_head(args);
        assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
        assert!(!stderr.contains("Not shown:"), "{stderr}");
    };
    quiet(&["--no-heuristic"]);
    r.write(
        "heki.toml",
        &format!("{configured}\n[lint]\nheuristic = false\n"),
    );
    quiet(&[]);
    quiet(&["--select", "ALL"]);
}

/// How often a run with `HEKI_TIMING` analyzed the base, from its standard error.
fn base_analyses(stderr: &str) -> usize {
    let phases = (stderr.lines()).filter_map(|l| l.strip_prefix("heki timing: "));
    phases
        .filter(|l| l.trim_start().starts_with("base "))
        .count()
}

/// A check decides which files of the base it analyzes before it compares anything: those of the
/// change for suppression comments alone, every file when a finding, a file that does not parse
/// or the count of the withheld reports needs them, and not both.
#[test]
fn since_analyzes_the_base_once_for_everything_it_compares() {
    let r = Repo::new("base_once");
    let config = "[lint.inline-suppressions]\ndeny = \"all\"\n\n[[import-boundaries]]\nname = \"core\"\nimporters = [\"core\"]\nforbid-imports = [\"web\"]\n";
    r.init_git()
        .write("heki.toml", config)
        .write("web.py", "")
        .write("app.py", "import time\n")
        .write("core.py", "import time\n")
        .write("other.py", "import time\n")
        .commit_all("initial");
    let parts = [
        ("app.py", "\n\nx: int = \"a\"  # type: ignore\n"),
        (
            "app.py",
            "\n\nasync def new(delay):\n    time.sleep(delay)\n",
        ),
        ("core.py", "\nimport web\n"),
        ("other.py", "\ndef f(:\n"),
    ];
    for chosen in 1..1_u32 << parts.len() {
        let has = |at: usize| chosen & (1 << at) != 0;
        for rel in ["app.py", "core.py", "other.py"] {
            let added = (parts.iter().enumerate()).filter(|(at, part)| has(*at) && part.0 == rel);
            let added: String = added.map(|(_, part)| part.1).collect();
            r.write(rel, &format!("import time\n{added}"));
        }
        for mode in [&[][..], &["--fix"], &["--diff"]] {
            let mut command = common::heki_command();
            let args = ["check", "--since", "HEAD", "--output-format", "concise"];
            command.args(args).args(mode).current_dir(&r.dir);
            let (_, stdout, stderr) = common::output(command.env("HEKI_TIMING", "1"));
            let analyses = base_analyses(&stderr);
            // A preview counts no withheld report, so it has nothing to ask of the base for one.
            let preview = mode == ["--diff"];
            let asks = !preview || chosen != 0b10;
            // Fixes are chosen before the files that do not parse are compared: comments alone
            // had the changed files analyzed by then.
            let of_comments = has(0) && !has(2) && (preview || !has(1));
            let later = !mode.is_empty() && has(3) && of_comments;
            let asked = usize::from(asks) + usize::from(later);
            assert_eq!(analyses, asked, "{chosen:b} {mode:?}: {stderr}");
            if !preview {
                let counted = stderr.contains("Not shown: 1 heuristic report(s)");
                assert_eq!(counted, has(1), "{chosen:b} {mode:?}: {stderr}");
                assert_eq!(stdout.contains("app.py:4:"), has(0), "{chosen:b}: {stdout}");
            }
        }
    }
}

/// The count needs the whole base where the reports on suppression comments need its changed files
/// alone. A base that cannot be analyzed as a whole (its registration module names a class the
/// change adds) loses the count and changes neither the reports nor the exit code.
#[test]
fn since_compares_suppression_comments_without_the_count() {
    let r = Repo::new("comments_without_count");
    let config = "[lint.inline-suppressions]\ndeny = \"all\"\n\n[[effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"parsers.LocalParser.*\"]\n\n[[lambda-parameters]]\npassed-to = \"tables.gate\"\nparameter = \"check\"\nclasses = [\"parsers.Local*\"]\n";
    let tables = "def gate(name, check):\n    return check\n\n\nGATE = gate(\"a\", lambda self: bool(self.config))\n";
    let parser = "\n\nclass LocalParser:\n    results: list[int] = []\n";
    let handler = "\n\nasync def new(delay):\n    time.sleep(delay)\n";
    r.init_git()
        .write("heki.toml", config)
        .write("tables.py", tables)
        .write(
            "parsers.py",
            "import time\n\nx: int = \"a\"  # type: ignore\n",
        )
        .commit_all("initial");
    let changed = format!("import time\n\nx: int = \"ab\"  # type: ignore\n{parser}{handler}");
    let since = |more: &[&str]| {
        let args = ["--since", "HEAD", "--output-format", "concise"];
        r.check(&[&args[..], more].concat())
    };
    r.write("parsers.py", &changed);
    for more in [&[][..], &["--no-heuristic"]] {
        let (code, stdout, stderr) = since(more);
        assert_eq!((code, stdout.as_str()), (0, ""), "{more:?}: {stderr}");
        assert!(!stderr.contains("Not shown:"), "{more:?}: {stderr}");
        assert!(!stderr.contains("could not analyze"), "{more:?}: {stderr}");
    }
    // An analysis that fails is not tried again, neither for the count nor when the changed files
    // fail to analyze alone too (the registration module is one of them).
    let analyses = || {
        let mut timed = common::heki_command();
        timed.args(["check", "--since", "HEAD"]).current_dir(&r.dir);
        let (_, _, stderr) = common::output(timed.env("HEKI_TIMING", "1"));
        base_analyses(&stderr)
    };
    assert_eq!(analyses(), 2);
    r.write("tables.py", &format!("{tables}\n"));
    assert_eq!(analyses(), 2);
    r.write("tables.py", tables);
    // A pass that fixes a finding needed the whole base, the last one compares comments again.
    r.write(
        "parsers.py",
        &format!("{changed}\n\ndef copied(items):\n    out = []\n    for i in items:\n        out = out + [i]\n    return out\n"),
    );
    let (code, stdout, stderr) = since(&["--extend-select", "OPT101", "--fix"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    // A finding needs the whole base, and the run says that there is none.
    r.write("parsers.py", &changed.replace("delay)\n", "1)\n"));
    let (code, _, stderr) = since(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("could not analyze the project at `HEAD`"),
        "{stderr}"
    );
}

#[test]
fn since_counts_no_withheld_report_when_git_cannot_read_the_base() {
    let r = Repo::new("withheld_missing_blob");
    r.init_git()
        .write("app.py", "ready = True\n")
        .write("gone.py", "x = 1\n")
        .commit_all("initial");
    let blob = r.git(&["rev-parse", "HEAD:gone.py"]);
    let (dir, name) = blob.trim().split_at(2);
    let object = r.dir.join(".git/objects").join(dir).join(name);
    std::fs::remove_file(r.dir.join("gone.py")).unwrap();
    r.write(
        "app.py",
        "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)\n",
    );
    let (_, _, stderr) = r.since_head(&[]);
    assert!(stderr.contains("Not shown: 1 heuristic"), "{stderr}");
    std::fs::remove_file(object).unwrap();
    // No report depends on the base, so no note says that it is missing.
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    assert!(!stderr.contains("could not analyze"), "{stderr}");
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
    // yet the report on that line is new; the 4 syntax errors `HEAD` had do not fail the run.
    r.write(
        "app/service.py",
        "import time\n\nasync def handler():\n    time.sleep(1)\n",
    );
    // First cached run populates the cache; second identical run hits the cache cleanly.
    let (code, stdout, stderr) = r.check_cached(&["--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app/service.py:4:5: EFF101"), "{stdout}");
    assert!(!stdout.contains("invalid-syntax"), "{stdout}");
    assert!(stderr.contains(&there_at_head(4)), "{stderr}");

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
            "a = 1\nlegacy = 2  # heki: ignore\nc = 3\n",
        )
        .write("app/remap.py", "def f(items):\n    return items\n\nx = 1\n")
        .write("app/triple_plus.py", "a = 1\nb = 2\nc = 3\nd = 4\n")
        .commit_all("initial");

    // Empty diff still validates configuration errors (exit code 2).
    let (code, _, stderr) = r.check(&["--since", "HEAD", "--config", "missing.toml"]);
    assert_eq!(code, 2, "{stderr}");

    // 1. Tracked file with spaces in its path is detected.
    r.write("has spaces/mod.py", "x = 1  # heki: ignore\n");
    // 2. Deletion-only change removing early `return` exposes EFF101.
    r.write(
        "app/delete_only.py",
        "import time\n\nasync def f(flag):\n    time.sleep(1)\n",
    );
    // 3. `diff.interHunkContext = 3` must not flag untouched line 2 between edits on lines 1 and 3.
    r.git(&["config", "diff.interHunkContext", "3"]);
    r.write(
        "app/interhunk.py",
        "a = 10\nlegacy = 2  # heki: ignore\nc = 30\n",
    );
    // 4. Added `++ value` line (`+++ value` in diff) must not drop subsequent hunks.
    r.write(
        "app/triple_plus.py",
        "a = 1\nb = ++ 2\nc = 3\nd = 4  # heki: ignore\n",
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
    // reports a newly added `# heki: ignore` and never rewrites an untouched following function
    // that shifts onto the old edited line.
    let r2 = Repo::new("multiline_fix_remap");
    r2.init_git()
        .write(
            "app/m.py",
            "def f(items):\n    out = list(items)\n    return out\n\ndef untouched(items):\n    xs = []\n    for j in items:\n        xs = xs + [j]\n    return xs\n",
        )
        .commit_all("initial");
    // Write a multiline list concat in `f` and add a suppression below it.
    r2.write(
        "app/m.py",
        "def f(items):\n    out = []\n    for i in items:\n        out = out + [\n            i + 1\n        ]\n    z = 1  # heki: ignore\n    return out\n\ndef untouched(items):\n    xs = []\n    for j in items:\n        xs = xs + [j]\n    return xs\n",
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
    r3.write("app/a.py", "x = 1  # heki: ignore\n");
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

/// An async handler that waits, with a line of its own for `extra`.
fn handler(extra: &str) -> String {
    format!("import time\n\n\nasync def handler():\n{extra}    time.sleep(1)\n")
}

const LOG_LINE: &str = "    print(\"called\")\n";

fn there_at_head(reports: usize) -> String {
    format!("note: {reports} report(s) were there at `HEAD` and do not fail this run\n")
}

impl Repo {
    /// `heki check --since HEAD` with the concise output.
    fn since_head(&self, args: &[&str]) -> (i32, String, String) {
        self.check(&[&["--since", "HEAD", "--output-format", "concise"], args].concat())
    }

    /// Nothing is shown, and the note counts `reports` that `HEAD` had.
    #[track_caller]
    fn only_old(&self, reports: usize) {
        let (code, stdout, stderr) = self.since_head(&[]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains("No new reports in changes"), "{stderr}");
        assert!(stderr.contains(&there_at_head(reports)), "{stderr}");
    }

    /// The run fails on each of `reports`, shows as many, and has no note on old ones.
    #[track_caller]
    fn only_new(&self, reports: &[&str]) {
        self.new_beside_old(reports, 0);
    }

    /// The run fails on each of `reports`, shows as many, and its note counts `old` that `HEAD`
    /// had.
    #[track_caller]
    fn new_beside_old(&self, reports: &[&str], old: usize) {
        let (code, stdout, stderr) = self.since_head(&[]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        for report in reports {
            assert!(stdout.contains(report), "{report}: {stdout}");
        }
        assert_eq!(stdout.lines().count(), reports.len(), "{stdout}");
        assert_eq!(stderr.contains("were there at"), old > 0, "{stderr}");
        assert!(old == 0 || stderr.contains(&there_at_head(old)), "{stderr}");
    }
}

#[test]
fn since_leaves_out_a_report_the_base_had_in_every_format() {
    let r = Repo::new("old_report");
    r.init_git()
        .write("app.py", &handler(""))
        .commit_all("initial");
    r.write("app.py", &handler(LOG_LINE));
    let status = r.git(&["status", "--porcelain"]);
    for format in ["full", "concise", "json", "sarif", "github"] {
        let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--output-format", format]);
        assert_eq!(code, 0, "{format}: {stdout}{stderr}");
        assert!(!stdout.contains("EFF101"), "{format}: {stdout}");
        assert_eq!(stderr.matches(&there_at_head(1)).count(), 1, "{stderr}");
    }
    assert_eq!(r.git(&["status", "--porcelain"]), status);

    // A second waiting call of the kind shows both: the baseline matching counts sites.
    let twice = format!("{LOG_LINE}    time.sleep(2)\n");
    r.write("app.py", &handler(&twice))
        .only_new(&["app.py:6:5: EFF101", "app.py:7:5: EFF101"]);
    let (code, stdout, _) = r.check(&["--since", "HEAD", "--output-format", "github"]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(stdout.matches("::error").count(), 2, "{stdout}");
    // A waiting call of another kind shows itself alone, beside the note. Its rule warns about
    // slower code, and what a change adds of it fails the run.
    r.write("app.py", &handler("    open(\"log\").read()\n"));
    let args = ["--extend-select", "EFF105"];
    let (code, stdout, stderr) = r.since_head(&args);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:5:5: EFF105"), "{stdout}");
    assert!(!stdout.contains("EFF101"), "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_reports_what_an_edit_makes_of_unchanged_lines() {
    let r = Repo::new("new_on_old_lines");
    let sync = handler("").replace("async def", "def");
    let returns_early = handler("    return 1\n");
    r.init_git()
        .write("turned.py", &sync)
        .write("early.py", &returns_early)
        .write("pkg/__init__.py", "")
        .write(
            "pkg/util.py",
            "import time\n\n\ndef helper():\n    return 1\n",
        )
        .write(
            "pkg/api.py",
            "from pkg.util import helper\n\n\nasync def endpoint():\n    return helper()\n",
        )
        .commit_all("initial");
    r.write("turned.py", &handler(""))
        .write("early.py", &handler(""))
        .write(
            "pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n    return 1\n",
        )
        .only_new(&[
            "turned.py:5:5: EFF101",
            "early.py:5:5: EFF101",
            "pkg/api.py:5:12: EFF101",
        ]);
    // Once they are committed, another edit of the same functions fails nothing.
    r.commit_all("waiting")
        .write("turned.py", &handler(LOG_LINE))
        .write(
            "pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(2)\n    return 1\n",
        )
        .only_old(3);
}

/// An edit of one module can make an old import of another one fail: the report is new, on a line
/// that did not change.
#[test]
fn since_reports_the_circular_import_an_edit_of_another_module_makes_fail() {
    let r = Repo::new("circular_import");
    let failing = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    r.init_git()
        .write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/a.py",
            "def helper_a():\n    return 1\n\n\nfrom pkg.b import helper_b\n",
        )
        .write(
            "pkg/b.py",
            "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n",
        )
        .commit_all("initial");
    r.write("pkg/a.py", failing)
        .only_new(&["pkg/b.py:5:19: IMP102 [error]"]);
    r.commit_all("failing")
        .write(
            "pkg/a.py",
            &format!("{failing}\n\ndef more():\n    return 3\n"),
        )
        .only_old(1);
}

#[test]
fn since_follows_renamed_files_and_takes_renamed_functions_as_new() {
    let r = Repo::new("renames");
    r.init_git()
        .write("jobs/old.py", &handler(""))
        .write("gone.py", "def gone():\n    return 1\n")
        .write("kept.py", &handler(""))
        .commit_all("initial");
    // Git may be told not to look for renames: the diff of the run does.
    r.git(&["config", "diff.renames", "false"]);
    r.git(&["mv", "jobs/old.py", "jobs/new name.py"]);
    r.write("jobs/new name.py", &handler(LOG_LINE)).only_old(2);

    let renamed = handler("").replace("handler", "on_event");
    r.write("kept.py", &renamed)
        .write("added.py", &handler(LOG_LINE));
    std::fs::remove_file(r.dir.join("gone.py")).unwrap();
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("kept.py:5:5: EFF101"), "{stdout}");
    assert!(stdout.contains("added.py:6:5: EFF101"), "{stdout}");
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
    // The same from a directory below the top, and with that directory as the path.
    let (code, stdout, stderr) = r.since_head(&["jobs"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_knows_the_targets_of_a_renamed_module() {
    let r = Repo::new("renamed_module");
    let helpers = |extra: &str| {
        format!(
            "def helper():\n    return 1\n\n\ndef uses():\n{extra}    return helper()\n\n\ndef other():\n    return 2\n"
        )
    };
    let user = "def run():\n    return helper()\n";
    r.init_git()
        .write(
            "heki.toml",
            "[[call-owners]]\nname = \"helper\"\ntargets = [\"pkg.*.helper\"]\nallowed-callers = [\"pkg.*.other\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/old.py", &helpers(""))
        .write("pkg/older.py", &helpers(""))
        .write("user.py", &format!("from pkg.old import helper\n\n\n{user}"))
        .commit_all("initial");
    r.git(&["mv", "pkg/old.py", "pkg/new.py"]);
    r.write("pkg/new.py", &helpers(LOG_LINE))
        .write("pkg/older.py", &helpers(LOG_LINE))
        .write(
            "user.py",
            &format!(
                "from pkg.new import helper\n\n\n{}",
                user.replace("helper()", "helper() + 1")
            ),
        )
        .only_old(3);
}

#[test]
fn since_reads_deleted_files_of_the_base() {
    let r = Repo::new("deleted_helper");
    let helper = "import time\n\n\ndef helper():\n    time.sleep(1)\n";
    let caller = "from old.waits import helper\n\n\nasync def endpoint():\n    helper()\n";
    r.init_git()
        .write("app.py", caller)
        .write("old/__init__.py", "")
        .write("old/waits.py", helper)
        .commit_all("initial");
    // The base waits through a file, and a directory, that is gone from the disk: the call of
    // the change is the same one, now without the helper.
    std::fs::remove_dir_all(r.dir.join("old")).unwrap();
    r.write("app.py", &handler("").replace("handler", "endpoint"))
        .only_old(1);
}

#[test]
fn since_compares_files_that_do_not_parse_or_decode() {
    let r = Repo::new("syntax");
    r.init_git()
        .write("broken.py", "def broken(:\n")
        .write("stops.py", "x = 1\n")
        .commit_all("initial");
    std::fs::write(r.dir.join("latin.py"), b"x = '\xe9'\n").unwrap();
    r.commit_all("undecodable");
    r.write("broken.py", "y = 1\n\n\ndef broken(:\n");
    std::fs::write(r.dir.join("latin.py"), b"x = '\xe9\xe9'\n").unwrap();
    r.only_old(2);

    r.write("stops.py", "x = = 1\n");
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("stops.py:1:5: invalid-syntax"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stderr.contains(&there_at_head(2)), "{stderr}");
}

#[test]
fn since_compares_contract_reports_also_those_no_baseline_holds() {
    let r = Repo::new("contracts");
    let core =
        |extra: &str| format!("import time\n\n\ndef plan():\n{extra}    return time.time()\n");
    r.init_git()
        .write(
            "heki.toml",
            "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"core\"]\nforbid = [\"nondeterminism\"]\nbaseline = \"never\"\n",
        )
        .write("core.py", &core(""))
        .commit_all("initial");
    r.write("core.py", &core(LOG_LINE)).only_old(1);
    r.write("core.py", &core("    import random\n    random.random()\n"));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("EFF201"), "{stdout}");
}

#[test]
fn since_applies_a_baseline_beside_the_base() {
    let r = Repo::new("baseline_beside");
    r.init_git()
        .write("old.py", &handler(""))
        .write("recorded.py", "x = 1\n")
        .commit_all("initial");
    // The baseline holds a report the base did not have, and lost the one the base had.
    r.write("old.py", "x = 1\n")
        .write("recorded.py", &handler(""));
    let baseline = ["--baseline", "b.toml"];
    let (code, _, stderr) = r.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    r.write("old.py", &handler(LOG_LINE))
        .write("recorded.py", &handler(LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&baseline);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
    let (code, stdout, stderr) = r.since_head(&["--no-baseline"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("recorded.py:6:5: EFF101"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
}

#[test]
fn since_compares_a_dirty_tree_with_the_merge_base() {
    let r = Repo::new("dirty_tree");
    r.init_git()
        .write("app.py", &handler(""))
        .write("other.py", "x = 1\n")
        .commit_all("initial");
    r.git(&["checkout", "-b", "work"]);
    r.write("app.py", &handler(LOG_LINE)).commit_all("log");
    r.git(&["checkout", "main"]);
    // What the branch did not fork from says nothing about its reports.
    r.write("app.py", "x = 1\n").commit_all("gone on main");
    r.git(&["checkout", "work"]);
    // Staged, unstaged and untracked at once.
    r.write("other.py", &handler(""));
    r.git(&["add", "other.py"]);
    r.write("other.py", &handler(LOG_LINE))
        .write("new.py", &handler(""));
    let (code, stdout, stderr) = r.check(&["--since", "main", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let reports: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let paths: Vec<&str> = (reports.as_array().unwrap().iter())
        .map(|d| d["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["new.py", "other.py"], "{stdout}");
    assert!(
        stderr.contains("note: 1 report(s) were there at `main` and do not fail this run"),
        "{stderr}"
    );
}

#[test]
fn since_compares_exact_reports_with_heuristic_ones_and_snapshots_with_the_same_file() {
    let r = Repo::new("certainty");
    let waits = |argument: &str| {
        format!("import time\n\n\nasync def handler(delay):\n    time.sleep({argument})\n")
    };
    r.init_git()
        .write("app.py", &waits("delay"))
        .commit_all("initial");
    r.write("app.py", &waits("1"));
    let (code, stdout, stderr) = r.since_head(&["--heuristic"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:5:5: EFF101"), "{stdout}");
    assert!(!stderr.contains("were there at"), "{stderr}");

    // `MUT103` compares both sides with the snapshot in the project.
    r.write("heki.toml", "[lint]\nextend-select = [\"MUT103\"]\n")
        .write("app.py", "def handler():\n    return 1\n");
    let snapshot = common::heki_command()
        .args(["snapshot", "--write"])
        .current_dir(&r.dir)
        .output()
        .expect("run heki");
    assert!(snapshot.status.success());
    let sleeps = "import time\n\n\ndef handler():\n    time.sleep(1)\n    return 1\n";
    r.write("app.py", sleeps).commit_all("sleeps");
    r.write("app.py", &sleeps.replace("return 1", "return 2"));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_fixes_only_what_the_base_did_not_have() {
    let r = Repo::new("fix_new_only");
    let grows = |name: &str, extra: &str| {
        format!(
            "def {name}(items):\n{extra}    out = []\n    for i in items:\n        out = out + [i]\n    return out\n"
        )
    };
    r.init_git()
        .write("app.py", &grows("old", ""))
        .commit_all("initial");
    r.write("app.py", &grows("old", LOG_LINE));
    let select = ["--extend-select", "OPT101", "--since", "HEAD"];
    let (code, stdout, stderr) = r.check(&[&select[..], &["--diff"]].concat());
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert_eq!(stderr.matches(&there_at_head(1)).count(), 1, "{stderr}");

    let both = format!("{}\n\n{}", grows("old", LOG_LINE), grows("new", ""));
    r.write("app.py", &both);
    let (code, stdout, stderr) = r.check(&[&select[..], &["--fix"]].concat());
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains("Fixed 1 issue(s)"), "{stderr}");
    assert_eq!(stderr.matches(&there_at_head(1)).count(), 1, "{stderr}");
    let after = std::fs::read_to_string(r.dir.join("app.py")).unwrap();
    assert_eq!(after.matches("out = out + [i]").count(), 1, "{after}");
}

#[test]
fn since_shows_every_report_when_git_cannot_read_the_base() {
    let r = Repo::new("missing_blob");
    r.init_git()
        .write("app.py", &handler(""))
        .write("gone.py", "x = 1\n")
        .commit_all("initial");
    let blob = r.git(&["rev-parse", "HEAD:gone.py"]);
    let (dir, name) = blob.trim().split_at(2);
    let object = r.dir.join(".git/objects").join(dir).join(name);
    std::fs::remove_file(r.dir.join("gone.py")).unwrap();
    r.write("app.py", &handler(LOG_LINE)).only_old(1);
    std::fs::remove_file(object).unwrap();
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:6:5: EFF101"), "{stdout}");
    assert!(
        stderr.contains("note: heki could not analyze the project at `HEAD` (git cannot read its `gone.py`), so it shows every report, also those that were there already\n"),
        "{stderr}"
    );
}

/// A project whose contract names the calls of `Store.save`, with `calls` in one function.
fn saves(calls: &str) -> String {
    format!(
        "class Store:\n    def save(self):\n        return 1\n\n\ndef run(x, s: Store):\n{calls}    return s\n"
    )
}

const SAVES_CONTRACT: &str = "\
[[call-owners]]
name = \"saves\"
targets = [\"**.Store.save\"]
allowed-callers = [\"app.Store.save\"]
unresolved = \"report\"
";

#[test]
fn since_counts_what_a_baseline_holds_once() {
    let r = Repo::new("held_twice");
    let old = saves("    x.save()\n");
    r.init_git()
        .write("heki.toml", SAVES_CONTRACT)
        .write("app.py", &old)
        .commit_all("initial");
    let record = ["--heuristic", "--baseline", "b.toml", "--update-baseline"];
    let (code, _, stderr) = r.check(&record);
    assert_eq!(code, 0, "{stderr}");
    // The unresolved call is in the baseline and at `HEAD`. It allows no call beside it, on
    // either side, although a resolved call may be the unresolved one of before.
    r.write("app.py", &saves("    x.save()\n    s.save()\n"));
    let args = ["--heuristic", "--baseline", "b.toml"];
    let (code, stdout, stderr) = r.since_head(&args);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:8:5: MUT204"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    // The baseline holds the old one, so the note on `HEAD` has none to count.
    assert!(!stderr.contains("were there at"), "{stderr}");
}

#[test]
fn since_fixes_only_what_neither_a_baseline_nor_the_base_had() {
    let r = Repo::new("fix_new_to_both");
    let grows = |name: &str| {
        format!(
            "def {name}(items):\n    out = []\n    for i in items:\n        out = out + [i]\n    return out\n"
        )
    };
    r.init_git()
        .write("app.py", &grows("old"))
        .write("recorded.py", "x = 1\n")
        .commit_all("initial");
    r.write("app.py", "x = 1\n")
        .write("recorded.py", &grows("kept"));
    let select = ["--extend-select", "OPT101", "--baseline", "b.toml"];
    let (code, _, stderr) = r.check(&[&select[..], &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{stderr}");
    // One is in the baseline, one was at `HEAD`, and only the third is new to both.
    let app = grows("old").replace("    out = []\n", "    print(1)\n    out = []\n");
    r.write("app.py", &format!("{app}\n\n{}", grows("new")));
    let since = ["--since", "HEAD", "--fix"];
    let (code, stdout, stderr) = r.check(&[&select[..], &since].concat());
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains("Fixed 1 issue(s)"), "{stderr}");
    let read = |rel: &str| std::fs::read_to_string(r.dir.join(rel)).unwrap();
    assert_eq!(read("app.py").matches("out = out + [i]").count(), 1);
    assert_eq!(read("recorded.py"), grows("kept"));
}

const WAITS: &str = "import time\n\n\ndef helper():\n    time.sleep(1)\n";

/// An async function that calls `helper` of `module`, with a line of its own for `extra`.
fn calls_helper(module: &str, extra: &str) -> String {
    format!("from {module} import helper\n\n\nasync def endpoint():\n{extra}    helper()\n")
}

/// A project whose workspace takes its members from `packages`.
const WORKSPACE: &str =
    "[project]\nname = \"t\"\n\n[tool.uv.workspace]\nmembers = [\"packages/*\"]\n";

#[test]
fn since_knows_the_files_the_base_did_not_have() {
    let r = Repo::new("new_without_hunks");
    r.init_git()
        .write("old.py", WAITS)
        .write("new.pyi", "def helper() -> None: ...\n")
        .write("app.py", &calls_helper("new", ""))
        .commit_all("initial");
    // `new.py` has no changed line: at `HEAD`, only its stub was there and nothing waited.
    r.git(&["mv", "old.py", "new.py"]);
    r.write("app.py", &calls_helper("new", LOG_LINE))
        .only_new(&["app.py:6:5: EFF101"]);

    // An empty file has no changed line either. This one makes `beta` a package an import finds.
    let r = Repo::new("new_empty");
    r.init_git()
        .write("pyproject.toml", WORKSPACE)
        .write("packages/b/pyproject.toml", "[project]\nname = \"b\"\n")
        .write("packages/b/beta/waits.py", WAITS)
        .write("app.py", &calls_helper("beta.waits", ""))
        .commit_all("initial");
    r.write("packages/b/beta/__init__.py", "")
        .write("app.py", &calls_helper("beta.waits", LOG_LINE));
    r.git(&["add", "-A"]);
    r.only_new(&["app.py:6:5: EFF101"]);
}

#[cfg(unix)]
#[test]
fn since_keeps_apart_a_file_and_the_link_that_replaced_it() {
    let r = Repo::new("became_a_link");
    r.init_git()
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki]\nextend-exclude = [\"z.py\"]\n",
        )
        .write(
            "app.py",
            "import time\n\n\nasync def handler():\n    return 1\n",
        )
        .write("z.py", &handler(""))
        .commit_all("initial");
    std::fs::remove_file(r.dir.join("z.py")).unwrap();
    std::os::unix::fs::symlink("app.py", r.dir.join("z.py")).unwrap();
    // The run names the file by the link or by its own name, as the directory lists them.
    r.write("app.py", &handler(LOG_LINE))
        .only_new(&[".py:6:5: EFF101"]);

    // A link of the base that is another now: git keeps where it led, heki does not follow it.
    r.write("app.py", &handler("")).commit_all("linked");
    std::fs::remove_file(r.dir.join("z.py")).unwrap();
    r.write("app.py", &handler(LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:6:5: EFF101"), "{stdout}");
    assert!(
        stderr.contains("note: heki could not analyze the project at `HEAD` (the symbolic link `z.py` changed), so it shows every report, also those that were there already\n"),
        "{stderr}"
    );
}

#[test]
fn since_finds_the_source_roots_and_packages_of_the_base() {
    // The last Python file below `src` made it a source root.
    let r = Repo::new("lost_source_root");
    let inlined = handler("").replace("handler", "endpoint");
    r.init_git()
        .write("src/waits.py", WAITS)
        .write("app.py", &calls_helper("waits", ""))
        .commit_all("initial");
    std::fs::remove_dir_all(r.dir.join("src")).unwrap();
    r.write("app.py", &inlined).only_old(1);

    // A package marker of today makes `src` a package, and no source root.
    let r = Repo::new("new_package_marker");
    r.init_git()
        .write("src/waits.py", WAITS)
        .write("app.py", &calls_helper("waits", ""))
        .commit_all("initial");
    r.write("src/__init__.py", "").write("app.py", &inlined);
    r.git(&["add", "-A"]);
    r.only_old(1);

    // A workspace member the workspace names, gone with its `pyproject.toml`.
    let r = Repo::new("lost_member");
    r.init_git()
        .write(
            "pyproject.toml",
            &WORKSPACE.replace("packages/*", "packages/b"),
        )
        .write("packages/b/pyproject.toml", "[project]\nname = \"b\"\n")
        .write("packages/b/beta/__init__.py", WAITS)
        .write("app.py", &calls_helper("beta", ""))
        .commit_all("initial");
    std::fs::remove_dir_all(r.dir.join("packages")).unwrap();
    r.write("app.py", &inlined).only_old(1);
}

#[test]
fn since_renames_modules_and_no_variable_called_like_one() {
    let r = Repo::new("variable_like_module");
    let grows = |extra: &str| {
        format!(
            "def grows(items):\n{extra}    out = []\n    for i in items:\n        out = out + [i]\n    return out\n"
        )
    };
    r.init_git()
        .write("heki.toml", "[lint]\nextend-select = [\"OPT101\"]\n")
        .write("out.py", "def write():\n    return 1\n")
        .write("app.py", &grows(""))
        .commit_all("initial");
    r.git(&["mv", "out.py", "other.py"]);
    r.write("app.py", &grows(LOG_LINE)).only_old(1);
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
}

#[test]
fn since_knows_a_call_on_either_class_after_one_moved() {
    let r = Repo::new("renamed_member");
    let class = "class Store:\n    def save(self):\n        return 1\n";
    let caller = |module: &str, extra: &str| {
        format!(
            "from pkg.b import Store as B\nfrom {module} import Store as A\n\n\ndef run(s: A | B):\n{extra}    s.save()\n"
        )
    };
    r.init_git()
        .write(
            "heki.toml",
            &SAVES_CONTRACT.replace("app.Store.save", "pkg.b.Store.save"),
        )
        .write("pkg/__init__.py", "")
        .write("pkg/a.py", class)
        .write("pkg/b.py", class)
        .write("app.py", &caller("pkg.a", ""))
        .commit_all("initial");
    // The names of the two classes change their order.
    r.git(&["mv", "pkg/a.py", "pkg/z.py"]);
    r.write("app.py", &caller("pkg.z", LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&["--heuristic"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_leaves_out_of_the_base_what_the_run_leaves_out() {
    // A deleted module that shadows one of the standard library changes what `time.sleep` is,
    // unless an exclude or an ignore file keeps it out of the analysis on both sides.
    let r = Repo::new("excluded_of_the_base");
    r.init_git()
        .write("time.py", "def sleep(seconds):\n    return seconds\n")
        .write("app.py", &handler(""))
        .commit_all("initial");
    let ruff = "[project]\nname = \"t\"\n\n[tool.ruff]\nextend-exclude = [\"time.py\"]\n";
    std::fs::remove_file(r.dir.join("time.py")).unwrap();
    r.write("app.py", &handler(LOG_LINE));
    r.only_new(&["app.py:6:5: EFF101"]);
    r.write("pyproject.toml", ruff).only_old(1);
    r.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(".hekiignore", "time.py\n")
        .only_old(1);
    // Its bytes are read only when it is analyzed.
    std::fs::write(r.dir.join("time.py"), b"x = '\xe9'\n").unwrap();
    r.write("app.py", &handler("")).commit_all("undecodable");
    std::fs::remove_file(r.dir.join("time.py")).unwrap();
    r.write("app.py", &handler(LOG_LINE)).only_old(1);
}

#[test]
fn since_takes_files_git_does_not_track_as_they_are() {
    let r = Repo::new("ignored_and_untracked");
    r.init_git()
        .write(".gitignore", "generated.py\n")
        .write(".ignore", "!generated.py\n")
        .write("app.py", &calls_helper("generated", ""))
        .commit_all("initial");
    // Git tells nothing of a file it ignores: the one of today stands for that of the base.
    r.write("generated.py", WAITS)
        .write("app.py", &calls_helper("generated", LOG_LINE))
        .only_old(1);
    // An untracked file it does not ignore is new.
    std::fs::remove_file(r.dir.join("generated.py")).unwrap();
    r.write("app.py", &calls_helper("untracked", ""))
        .commit_all("other helper");
    r.write("untracked.py", WAITS)
        .write("app.py", &calls_helper("untracked", LOG_LINE))
        .only_new(&["app.py:6:5: EFF101"]);
}

#[test]
fn since_tells_when_a_submodule_changed() {
    let r = Repo::new("submodule");
    let library = Repo::new("submodule_library");
    library
        .init_git()
        .write("helpers.py", "def helper():\n    return 1\n")
        .commit_all("initial");
    let source = library.dir.to_str().unwrap();
    let add = [
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        source,
        "vendored",
    ];
    r.init_git().git(&add);
    r.write("app.py", &calls_helper("vendored.helpers", ""))
        .commit_all("initial");
    r.write("vendored/helpers.py", WAITS)
        .write("app.py", &calls_helper("vendored.helpers", LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:6:5: EFF101"), "{stdout}");
    assert!(
        stderr.contains("(git cannot read its `vendored/helpers.py`)"),
        "{stderr}"
    );
    // A run that leaves the submodule out needs none of its files.
    r.write(
        "pyproject.toml",
        "[tool.heki]\nextend-exclude = [\"vendored\"]\n",
    );
    let (_, _, stderr) = r.since_head(&[]);
    assert!(!stderr.contains("could not analyze"), "{stderr}");

    // It lost its last Python file: `time.py` hid the module of the library.
    let r = Repo::new("submodule_emptied");
    let library = Repo::new("submodule_time");
    library
        .init_git()
        .write("time.py", "def sleep(seconds):\n    return seconds\n")
        .commit_all("initial");
    let source = library.dir.to_str().unwrap();
    let allow = "protocol.file.allow=always";
    r.init_git()
        .write("pyproject.toml", "[tool.heki]\nsrc = [\"vendor\"]\n")
        .write("app.py", &handler(""))
        .git(&["-c", allow, "submodule", "add", source, "vendor"]);
    r.commit_all("initial");
    std::fs::remove_file(r.dir.join("vendor/time.py")).unwrap();
    r.write("app.py", &handler(LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("app.py:6:5: EFF101"), "{stdout}");
    // Without its repository, git does not say what it held.
    r.git(&["rm", "-q", "-f", "vendor"]);
    let (code, _, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("(the submodule `vendor` changed"),
        "{stderr}"
    );
}

#[test]
fn since_takes_a_submodule_that_is_not_checked_out_for_an_empty_directory() {
    let library = Repo::new("submodule_moved");
    library
        .init_git()
        .write("helpers.py", WAITS)
        .commit_all("initial");
    let whole = Repo::new("submodule_checked_out");
    let source = library.dir.to_str().unwrap();
    let allow = "protocol.file.allow=always";
    let vendored = "libs/vendored";
    whole
        .init_git()
        .write("app.py", &calls_helper("libs.vendored.helpers", ""))
        .write("old.py", &handler(""))
        .git(&["-c", allow, "submodule", "add", source, vendored]);
    whole.commit_all("initial");
    library.write("more.py", "x = 1\n").commit_all("more");
    whole.git(&["-C", vendored, "pull", "-q", "--ff-only"]);
    whole.commit_all("moved");
    // A clone without the submodule, whose index moves it from the commit `HEAD` has.
    let cloned = |name: &str, options: &[&str]| {
        let r = Repo {
            dir: common::fresh_dir(&format!("since_{name}")),
        };
        let from = whole.dir.to_str().unwrap();
        r.git(&[&["clone", "-q"], options, &[from, "."]].concat());
        r.git(&["reset", "-q", "--soft", "HEAD~1"]);
        r
    };

    // A change of the submodule alone changes no file of the project.
    let r = cloned("submodule_left_out", &[]);
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(
        stderr.contains("No changed Python files since HEAD."),
        "{stderr}"
    );
    // Neither side has the module `app.py` imports from it.
    r.write("app.py", &calls_helper("libs.vendored.helpers", LOG_LINE))
        .write("old.py", &handler(LOG_LINE))
        .only_old(1);
    r.write("new.py", &handler(""))
        .new_beside_old(&["new.py:5:5: EFF101"], 1);
    std::fs::remove_file(r.dir.join("new.py")).unwrap();
    // `HEAD` has nothing where the change adds one.
    std::fs::create_dir(r.dir.join("added")).unwrap();
    let commit = library.git(&["rev-parse", "HEAD"]);
    let entry = format!("160000,{},added", commit.trim());
    r.git(&["update-index", "--add", "--cacheinfo", &entry]);
    r.only_old(1);

    // A sparse checkout has not even the directory.
    let sparse = cloned("submodule_sparse", &["--sparse"]);
    assert!(!sparse.dir.join("libs").exists());
    sparse.write("old.py", &handler(LOG_LINE)).only_old(1);

    // Files that something else put there may be others than those of the base, and Git does not
    // say what one that is gone held, whether the change or a hand removed it.
    let not_analyzed = || {
        let (code, stdout, stderr) = r.since_head(&[]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert!(stdout.contains("old.py:6:5: EFF101"), "{stdout}");
        assert!(
            stderr.contains("(the submodule `libs/vendored` changed"),
            "{stderr}"
        );
    };
    let place = r.dir.join(vendored);
    r.write("libs/vendored/helpers.py", WAITS);
    not_analyzed();
    std::fs::remove_file(place.join("helpers.py")).unwrap();
    r.only_old(1);
    std::fs::remove_dir(&place).unwrap();
    not_analyzed();
    std::fs::create_dir(&place).unwrap();
    r.only_old(1);
    r.git(&["rm", "-q", "-f", vendored]);
    not_analyzed();
}

#[test]
fn since_checks_a_project_below_the_top_of_the_repository() {
    let r = Repo::new("project_below_the_top");
    r.init_git()
        .write("service/pyproject.toml", "[project]\nname = \"service\"\n")
        .write("service/src/old.py", WAITS)
        .write("service/app.py", &calls_helper("old", ""))
        .write("other/tool.py", &handler(""))
        .commit_all("initial");
    r.git(&["mv", "service/src/old.py", "service/src/new.py"]);
    r.git(&["mv", "other/tool.py", "other/moved.py"]);
    r.write("service/app.py", &calls_helper("new", LOG_LINE))
        .write("other/moved.py", &handler(LOG_LINE));
    let service = r.dir.join("service");
    let at = |dir: &std::path::Path, paths: &[&str]| {
        let out = common::heki_command()
            .args(["check", "--since", "HEAD", "--output-format", "concise"])
            .args(paths)
            .current_dir(dir)
            .output()
            .expect("run heki");
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        (out.status.code(), text(&out.stdout), text(&out.stderr))
    };
    let (code, stdout, stderr) = at(&service, &[]);
    assert_eq!(code, Some(0), "{stdout}{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
    // A path beside the project: its file is no part of the project's names, and is compared by
    // the path of the run.
    let (code, stdout, stderr) = at(&service, &[".", "../other"]);
    assert_eq!(code, Some(1), "{stdout}{stderr}");
    assert!(stdout.contains("../other/moved.py:6:5: EFF101"), "{stdout}");
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_writes_nothing_to_git_or_the_work_tree() {
    let r = Repo::new("writes_nothing");
    r.init_git()
        .write("app.py", &handler(""))
        .write("same.py", "x = 1\n")
        .commit_all("initial");
    // A file written again as it was: git would refresh its index on a diff.
    let past = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    let same = std::fs::File::options()
        .append(true)
        .open(r.dir.join("same.py"))
        .unwrap();
    same.set_modified(past).unwrap();
    r.write("app.py", &handler(LOG_LINE));
    let index = std::fs::read(r.dir.join(".git/index")).unwrap();
    r.only_old(1);
    assert_eq!(std::fs::read(r.dir.join(".git/index")).unwrap(), index);
}

#[test]
fn since_looks_for_the_directories_the_base_had() {
    let r = Repo::new("directory_of_the_base");
    r.init_git()
        .write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[build-system]\nrequires = [\"setuptools\"]\n",
        )
        .write("heki.toml", "[lint]\nextend-select = [\"IMP107\"]\n")
        .write("pkg/__init__.py", "")
        .write("pkg/old/__init__.py", "def read():\n    return 1\n")
        .write("pkg/old/names.txt", "a\n");
    let snapshot = common::heki_command()
        .args(["snapshot", "--write"])
        .current_dir(&r.dir)
        .output()
        .expect("run heki");
    assert!(snapshot.status.success());
    // At `HEAD` the module is gone and its directory still imports, as a namespace package.
    std::fs::remove_file(r.dir.join("pkg/old/__init__.py")).unwrap();
    r.commit_all("initial");
    r.write("pkg/__init__.py", "x = 1\n").only_old(1);
    // Without the last file of the directory, the import fails for certain.
    std::fs::remove_dir_all(r.dir.join("pkg/old")).unwrap();
    r.only_new(&["pkg/__init__.py:1:1: IMP107"]);
    // Then neither side has the directory.
    r.commit_all("gone");
    r.write("pkg/__init__.py", "x = 2\n").only_old(1);
    // A build script of the base may have made the module.
    r.write(
        "setup.py",
        "from setuptools import setup\n\nsetup(ext_modules=[])\n",
    )
    .commit_all("builds");
    std::fs::remove_file(r.dir.join("setup.py")).unwrap();
    r.write("pkg/__init__.py", "x = 3\n")
        .only_new(&["pkg/__init__.py:1:1: IMP107"]);
}

#[test]
fn since_judges_the_base_by_the_contracts_it_had() {
    let r = Repo::new("contracts_of_the_base");
    let helper = "def helper():\n    return 1\n";
    let caller = |module: &str, extra: &str| {
        format!("from pkg.{module} import helper\n\n\ndef run():\n{extra}    return helper()\n")
    };
    let contract = |target: &str| {
        format!(
            "[[call-owners]]\nname = \"helper\"\ntargets = [\"{target}\"]\nallowed-callers = [\"pkg.old.*\", \"pkg.new.*\"]\n"
        )
    };
    r.init_git()
        .write("pkg/__init__.py", "")
        .write("pkg/old.py", helper)
        .write("user.py", &caller("old", ""))
        .commit_all("initial");
    // A contract the change adds: the call was there before it, and no report of it.
    let reported = ["user.py:6:12: MUT204"];
    r.write("heki.toml", &contract("pkg.old.helper"))
        .write("user.py", &caller("old", LOG_LINE))
        .only_new(&reported);
    // One the base has finds nothing there when it names a module the base does not have.
    r.write("heki.toml", &contract("pkg.new.helper"))
        .write("user.py", &caller("old", ""))
        .commit_all("names a later module");
    r.git(&["mv", "pkg/old.py", "pkg/new.py"]);
    r.write("user.py", &caller("new", LOG_LINE))
        .only_new(&reported);
    // One that matches both names finds the same call.
    r.git(&["reset", "-q", "--hard"]);
    r.write("heki.toml", &contract("pkg.*.helper"))
        .commit_all("matches both");
    r.git(&["mv", "pkg/old.py", "pkg/new.py"]);
    r.write("user.py", &caller("new", LOG_LINE)).only_old(1);
}

#[test]
fn since_follows_a_file_whose_name_changes_its_case() {
    let r = Repo::new("case_only");
    r.init_git()
        .write(
            "Waits.py",
            &format!(
                "{WAITS}\n\n{}",
                handler("").replace("import time\n\n\n", "")
            ),
        )
        .write("app.py", &calls_helper("Waits", ""))
        .commit_all("initial");
    // On a file system that ignores case, the disk finds `Waits.py` afterwards too.
    r.git(&["mv", "Waits.py", "waits.py"]);
    let edited = r.dir.join("waits.py");
    let text = std::fs::read_to_string(&edited).unwrap();
    let logs = |text: &str| text.replace("handler():\n", &format!("handler():\n{LOG_LINE}"));
    std::fs::write(&edited, logs(&text)).unwrap();
    r.write("app.py", &calls_helper("waits", LOG_LINE))
        .only_old(2);
}

/// Where the file system tells the two names apart.
#[cfg(target_os = "linux")]
#[test]
fn since_keeps_apart_a_link_and_its_target_of_the_same_letters() {
    let r = Repo::new("link_of_same_letters");
    r.init_git()
        .write("App.py", &handler(""))
        .write("app.py", "x = 1\n")
        .commit_all("initial");
    std::fs::remove_file(r.dir.join("app.py")).unwrap();
    std::os::unix::fs::symlink("App.py", r.dir.join("app.py")).unwrap();
    r.write("App.py", &handler(LOG_LINE)).only_old(1);
}

#[cfg(unix)]
#[test]
fn since_lacks_the_new_target_of_a_link_that_led_nowhere() {
    let r = Repo::new("link_led_nowhere");
    r.init_git().write("app.py", "x = 1\n");
    std::os::unix::fs::symlink("added.py", r.dir.join("link.py")).unwrap();
    r.commit_all("initial");
    r.write("added.py", &handler(""))
        .only_new(&[".py:5:5: EFF101"]);
}

#[test]
fn since_reads_only_the_files_the_base_needs() {
    let r = Repo::new("unread_blobs");
    r.init_git()
        .write("a/app.py", &handler(""))
        .write("b/gone.py", "x = 1\n")
        .commit_all("initial");
    let blob = r.git(&["rev-parse", "HEAD:b/gone.py"]);
    let (dir, name) = blob.trim().split_at(2);
    std::fs::remove_file(r.dir.join(".git/objects").join(dir).join(name)).unwrap();
    std::fs::remove_file(r.dir.join("b/gone.py")).unwrap();
    r.write("a/app.py", &handler(LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&["a"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
    let (code, _, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("(git cannot read its `b/gone.py`)"),
        "{stderr}"
    );
}

#[test]
fn since_renames_no_module_in_a_quoted_key() {
    let r = Repo::new("quoted_key");
    let caller = |key: &str, extra: &str| {
        format!(
            "from model import Model\n\n\ndef change(m: Model):\n{extra}    m.extras[\"{key}\"] = 1\n"
        )
    };
    r.init_git()
        .write(
            "heki.toml",
            "[[write-owners]]\nname = \"extras\"\ntargets = ['model.Model.extras[\"old.a\"]', 'model.Model.extras[\"new.a\"]']\nallowed-writers = [\"model.Model.*\"]\n",
        )
        .write(
            "model.py",
            "class Model:\n    def __init__(self):\n        self.extras = {}\n",
        )
        .write("old.py", "a = 1\n")
        .write("app.py", &caller("old.a", ""))
        .commit_all("initial");
    r.git(&["mv", "old.py", "new.py"]);
    r.write("app.py", &caller("old.a", LOG_LINE)).only_old(1);
    r.write("app.py", &caller("new.a", LOG_LINE))
        .only_new(&["app.py:6:5: MUT201"]);
}

#[test]
fn since_leaves_old_syntax_errors_out_of_a_preview() {
    let r = Repo::new("preview_syntax");
    r.init_git()
        .write("broken.py", "def broken(:\n")
        .write("app.py", &handler(""))
        .commit_all("initial");
    r.write("broken.py", "x = 1\n\n\ndef broken(:\n")
        .write("app.py", &handler(LOG_LINE));
    let (code, stdout, stderr) = r.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(!stderr.contains("invalid-syntax"), "{stderr}");
    assert_eq!(stderr.matches(&there_at_head(2)).count(), 1, "{stderr}");
    r.write("stops.py", "x = = 1\n");
    let (code, _, stderr) = r.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr.matches("invalid-syntax").count(), 1, "{stderr}");
    assert!(stderr.contains("stops.py"), "{stderr}");
}

#[test]
fn since_follows_a_renamed_file_that_does_not_parse_from_a_directory_below() {
    let r = Repo::new("broken_renamed_below");
    r.init_git()
        .write("a/b.py", "def broken(:\n    pass\n")
        .commit_all("initial");
    r.git(&["mv", "a/b.py", "a/c.py"]);
    r.write("a/c.py", "def broken(:\n    pass\n# more\n")
        .only_old(1);
    let out = common::heki_command()
        .args(["check", "--since", "HEAD"])
        .current_dir(r.dir.join("a"))
        .output()
        .expect("run heki");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_compares_the_reports_of_test_code() {
    let r = Repo::new("test_code");
    let lost = |extra: &str| {
        format!(
            "def ordered(values: list[int]) -> list[int]:\n{extra}    list(values).sort()\n    return values\n"
        )
    };
    r.init_git()
        .write("tests/broken.py", "def broken(:\n")
        .write("tests/lost.py", &lost(""))
        .write("app/broken.py", "def broken(:\n")
        .commit_all("initial");
    r.write("tests/broken.py", "x = 1\n\n\ndef broken(:\n")
        .write("tests/lost.py", &lost(LOG_LINE))
        .write("app/broken.py", "x = 1\n\n\ndef broken(:\n")
        .only_old(3);

    // What the change adds to test code is shown: a rule's report passes, a broken file fails.
    r.write("tests/new_lost.py", &lost(""));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!((code, stdout.lines().count()), (0, 1), "{stdout}{stderr}");
    let (code, stdout, stderr) = r.since_head(&["--fail-on", "warning"]);
    assert_eq!((code, stdout.lines().count()), (1, 1), "{stdout}{stderr}");
    r.write("tests/new_broken.py", "def broken(:\n");
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("tests/new_broken.py:1:12: invalid-syntax [error]"),
        "{stdout}"
    );
    assert!(
        stdout.contains("tests/new_lost.py:2:5: MUT119 [warning]"),
        "{stdout}"
    );
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(stderr.contains(&there_at_head(3)), "{stderr}");
    let (code, _, stderr) = r.check(&["--since", "HEAD", "--diff"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(stderr.matches("invalid-syntax").count(), 1, "{stderr}");
    assert!(stderr.contains("tests/new_broken.py"), "{stderr}");
}

#[test]
fn a_new_slower_loop_fails_since_and_an_old_one_does_not() {
    let r = Repo::new("slower_loop");
    let load = |extra: &str| {
        format!(
            "import pandas as pd\n\n\ndef load(chunks: list[pd.DataFrame]) -> pd.DataFrame:\n{extra}    df = pd.DataFrame()\n    for chunk in chunks:\n        df = pd.concat([df, chunk])\n    return df\n"
        )
    };
    r.init_git()
        .write("old.py", &load(""))
        .commit_all("initial");
    r.write("old.py", &load(LOG_LINE)).only_old(1);
    r.write("new.py", &load(""))
        .new_beside_old(&["new.py:7:14: DATA101 [error] "], 1);
    // A run over the whole project passes, and so does a project that keeps such loops.
    let (code, stdout, stderr) = r.check(&["--output-format", "concise"]);
    assert_eq!((code, stdout.lines().count()), (0, 2), "{stdout}{stderr}");
    r.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nseverity = { DATA101 = \"warning\" }\n",
    );
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!((code, stdout.lines().count()), (0, 1), "{stdout}{stderr}");
}

#[test]
fn since_collapses_the_new_broken_files_into_one_line() {
    let r = Repo::new("test_code_collapse");
    r.init_git();
    for i in 1..=6 {
        r.write(&format!("tests/old_{i}.py"), "def broken(:\n")
            .write(&format!("app/old_{i}.py"), "def broken(:\n");
    }
    r.commit_all("initial");
    for i in 1..=6 {
        r.write(&format!("tests/old_{i}.py"), "x = 1\ndef broken(:\n")
            .write(&format!("app/old_{i}.py"), "x = 1\ndef broken(:\n");
    }
    r.only_old(12);
    let (_, _, stderr) = r.since_head(&[]);
    assert!(!stderr.contains("do not parse"), "{stderr}");

    for i in 1..=6 {
        r.write(&format!("tests/new_{i}.py"), "def broken(:\n")
            .write(&format!("app/new_{i}.py"), "def broken(:\n");
    }
    let note = "\n12 file(s) do not parse and fail the run (`app/new_1.py`, `app/new_2.py`, `app/new_3.py`, ...): fix them. ";
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!((code, stdout.as_str()), (1, ""), "{stderr}");
    assert!(stderr.contains(note), "{stderr}");
    assert!(stderr.contains(&there_at_head(12)), "{stderr}");
}

#[test]
fn since_says_which_source_roots_the_project_misses_now() {
    let r = Repo::new("missed_roots");
    let route = "from shop.rates import rate\n";
    r.init_git()
        .write("app.py", &handler(""))
        .write("backend/shop/__init__.py", "")
        .write("backend/shop/rates.py", "def rate():\n    return 1\n");
    for i in 0..10 {
        r.write(&format!("backend/shop/route_{i}.py"), route);
    }
    r.commit_all("initial");
    let line = |imports: usize| {
        format!(
            "{imports} import(s) name files below `backend`, which is no source root, so heki did not follow them: set `src = [\"backend\"]` in `heki.toml`, or under `[tool.heki]` in `pyproject.toml`\n"
        )
    };
    // The base is analyzed for the old report: it misses 10 imports, the project now 12.
    r.write("app.py", &handler(LOG_LINE))
        .write("backend/shop/route_10.py", route)
        .write("backend/shop/route_11.py", route)
        .only_old(1);
    for _ in 0..2 {
        // Without the cache's entry, then from it.
        let (_, _, stderr) = r.check_cached(&["--since", "HEAD"]);
        assert!(stderr.contains(&there_at_head(1)), "{stderr}");
        assert_eq!(stderr.matches("source root").count(), 1, "{stderr}");
        assert!(stderr.contains(&line(12)), "{stderr}");
    }
    let (_, _, stderr) = r.check(&["--since", "HEAD", "--output-format", "json"]);
    assert_eq!(stderr, there_at_head(1));
    let (code, stdout, _) = r.check(&["--since", "HEAD", "--output-format", "github"]);
    assert_eq!(code, 0, "{stdout}");
    assert_eq!(stdout, format!("::warning title=heki::{}", line(12)));

    // Only the base misses the source root.
    r.git(&["mv", "backend/shop", "shop"]);
    std::fs::remove_dir_all(r.dir.join("backend")).unwrap();
    r.only_old(1);
    let (_, _, stderr) = r.since_head(&[]);
    assert!(!stderr.contains("source root"), "{stderr}");
}

#[test]
fn since_takes_the_reports_of_a_file_that_leaves_the_test_code_as_new() {
    let r = Repo::new("out_of_test_code");
    let lost = |extra: &str| {
        format!(
            "def ordered(values: list[int]) -> list[int]:\n{extra}    list(values).sort()\n    return values\n"
        )
    };
    let broken = "def broken(:\n    pass\n";
    r.init_git()
        .write("tests/lost.py", &lost(""))
        .write("tests/broken.py", broken)
        .write("tests/stays.py", &lost(""))
        .write("app/enters.py", &lost(""))
        .commit_all("initial");
    std::fs::create_dir_all(r.dir.join("tests/unit")).unwrap();
    r.git(&["mv", "tests/stays.py", "tests/unit/stays.py"]);
    r.git(&["mv", "app/enters.py", "tests/enters.py"]);
    r.write("tests/unit/stays.py", &lost(LOG_LINE))
        .write("tests/enters.py", &lost(LOG_LINE))
        .only_old(4);

    std::fs::create_dir_all(r.dir.join("app")).unwrap();
    r.git(&["mv", "tests/lost.py", "app/lost.py"]);
    r.git(&["mv", "tests/broken.py", "app/broken.py"]);
    r.write("app/lost.py", &lost(LOG_LINE))
        .write("app/broken.py", &format!("{broken}# moved\n"));
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("app/lost.py:3:5: MUT119 [error]"),
        "{stdout}"
    );
    assert!(
        stdout.contains("app/broken.py:1:12: invalid-syntax [error]"),
        "{stdout}"
    );
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(stderr.contains(&there_at_head(2)), "{stderr}");

    // Nor has another file at the old path the reports of the one that left.
    r.write("app/broken.py", "x = 1\n    # broken no more\n")
        .write("tests/lost.py", &lost(LOG_LINE));
    let (code, stdout, stderr) = r.since_head(&["--fail-on", "warning"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.contains("tests/lost.py:3:5: MUT119 [warning]"),
        "{stdout}"
    );
}

#[test]
fn since_looks_for_the_renamed_files_again_after_a_fix() {
    let r = Repo::new("fix_ends_rename");
    let grows = |name: &str| {
        let item = "item_of_the_list_with_a_long_name_that_makes_up_most_of_the_file";
        format!(
            "\n\ndef {name}(items):\n    out = []\n    for {item} in items:\n        out = out + [{item}, {item}, {item}, {item}]\n    return out\n"
        )
    };
    r.init_git()
        .write(
            "old.py",
            &(handler("") + &grows("first") + &grows("second")),
        )
        .commit_all("initial");
    r.git(&["mv", "old.py", "new.py"]);
    let edited = handler(LOG_LINE) + &grows("third") + &grows("fourth");
    r.write("new.py", &edited);
    let args = [
        "--since",
        "HEAD",
        "--extend-select",
        "OPT101",
        "--output-format",
        "concise",
    ];
    // Git takes the file for renamed, so the waiting call is an old one.
    let (_, stdout, stderr) = r.check(&args);
    assert!(!stdout.contains("EFF101"), "{stdout}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
    // The fixed file is another one to git, whose reports are new to the run after the fix too.
    let (code, stdout, stderr) = r.check(&[&args[..], &["--fix"]].concat());
    assert!(stderr.contains("Fixed 2 issue(s)"), "{stderr}");
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("new.py:6:5: EFF101"), "{stdout}");
    let (after, shown, _) = r.check(&args);
    assert_eq!((after, shown), (code, stdout));
}

/// A configuration that can be read only once.
#[cfg(unix)]
#[test]
fn since_reads_the_configuration_once() {
    use std::io::Write as _;
    let r = Repo::new("piped_configuration");
    let config = "[[call-owners]]\nname = \"saves\"\ntargets = [\"app.Store.save\"]\nallowed-callers = [\"app.owner\"]\n";
    r.init_git()
        .write("app.py", &saves("    s.save()\n"))
        .commit_all("initial");
    r.write("app.py", &saves(&format!("{LOG_LINE}    s.save()\n")));
    let mut heki = common::heki_command()
        .args(["check", "--since", "HEAD", "--config", "/dev/stdin"])
        .args(["--output-format", "concise"])
        .current_dir(&r.dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("run heki");
    let mut stdin = heki.stdin.take().unwrap();
    stdin.write_all(config.as_bytes()).unwrap();
    drop(stdin);
    let out = heki.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    assert!(stderr.contains(&there_at_head(1)), "{stderr}");
}

#[test]
fn since_shows_every_report_when_git_cannot_read_a_build_script_of_the_base() {
    let r = Repo::new("missing_build_script");
    r.init_git()
        .write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write(
            "heki.toml",
            "extend-exclude = [\"setup.py\"]\n\n[lint]\nextend-select = [\"IMP107\"]\n",
        )
        .write("pkg/__init__.py", "")
        .write("pkg/old.py", "def read():\n    return 1\n")
        .write("setup.py", "from setuptools import setup\n\nsetup()\n");
    let snapshot = common::heki_command()
        .args(["snapshot", "--write"])
        .current_dir(&r.dir)
        .output()
        .expect("run heki");
    assert!(snapshot.status.success());
    std::fs::remove_file(r.dir.join("pkg/old.py")).unwrap();
    r.commit_all("initial");
    let blob = r.git(&["rev-parse", "HEAD:setup.py"]);
    std::fs::remove_file(r.dir.join("setup.py")).unwrap();
    r.write("pkg/__init__.py", "x = 1\n").only_old(1);
    let (dir, name) = blob.trim().split_at(2);
    std::fs::remove_file(r.dir.join(".git/objects").join(dir).join(name)).unwrap();
    let (code, stdout, stderr) = r.since_head(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("pkg/__init__.py:1:1: IMP107"), "{stdout}");
    assert!(
        stderr.contains(
            "(git cannot read its `setup.py`), so it shows every report, also those that were there already\n"
        ),
        "{stderr}"
    );
}

#[test]
fn since_reads_the_other_files_of_the_base_from_git() {
    let r = Repo::new("manifest_of_the_base");
    r.init_git()
        .write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write("heki.toml", "[lint]\nextend-select = [\"IMP107\"]\n")
        .write("app.py", &handler(""))
        .write("pkg/__init__.py", "")
        .write("pkg/part/__init__.py", "")
        .write("pkg/part/old.py", "def read():\n    return 1\n")
        .write("pkg/part/pyproject.toml", "[project]\nname = \"part\"\n");
    let snapshot = common::heki_command()
        .args(["snapshot", "--write"])
        .current_dir(&r.dir)
        .output()
        .expect("run heki");
    assert!(snapshot.status.success());
    std::fs::remove_file(r.dir.join("pkg/part/old.py")).unwrap();
    r.commit_all("initial");
    // The base is told with the manifest the change deletes, which builds nothing.
    let manifest = r.dir.join("pkg/part/pyproject.toml");
    std::fs::remove_file(&manifest).unwrap();
    r.write("app.py", &handler(LOG_LINE))
        .write("pkg/part/__init__.py", "x = 1\n")
        .only_old(2);
    // One that builds extension modules may have made the module, until the change drops that.
    r.git(&["checkout", "pkg", "app.py"]);
    r.write(
        "pkg/part/pyproject.toml",
        "[build-system]\nrequires = [\"cython\"]\n",
    )
    .commit_all("builds");
    r.write("pkg/part/pyproject.toml", "[project]\nname = \"part\"\n")
        .write("pkg/part/__init__.py", "x = 2\n")
        .new_beside_old(&["pkg/part/__init__.py:1:1: IMP107"], 1);
}

#[cfg(unix)]
#[test]
fn since_reads_the_text_a_link_led_to() {
    let r = Repo::new("link_to_text");
    r.init_git()
        .write("helper.txt", "def helper():\n    return 1\n")
        .write("app.py", &calls_helper("waits", ""));
    std::os::unix::fs::symlink("helper.txt", r.dir.join("waits.py")).unwrap();
    r.commit_all("initial");
    r.write("helper.txt", WAITS)
        .write("app.py", &calls_helper("waits", LOG_LINE))
        .only_new(&["app.py:6:5: EFF101"]);
}

/// A test added with the function it calls hides none of its reports, and one added later takes
/// none of the base's away.
#[test]
fn since_judges_a_new_function_without_the_test_added_with_it() {
    let r = Repo::new("tested");
    let orders = "class Order:\n    def __init__(self) -> None:\n        self.status = \"open\"\n";
    let close = "\n\ndef _close(order: Order) -> None:\n    order.status = \"closed\"\n";
    r.init_git()
        .write(
            "heki.toml",
            "[[write-owners]]\ntargets = [\"orders.Order.status\"]\nallowed-writers = [\"<tests>\"]\n",
        )
        .write("orders.py", orders)
        .commit_all("initial");
    r.write("orders.py", &format!("{orders}{close}"))
        .write(
            "test_orders.py",
            "from orders import Order, _close\n\n\ndef test_close() -> None:\n    _close(Order())\n",
        )
        .only_new(&["orders.py:7:5: MUT201"]);
    std::fs::remove_file(r.dir.join("test_orders.py")).unwrap();
    r.commit_all("close");
    r.write(
        "test_orders.py",
        "from orders import Order, _close\n\n\ndef test_close() -> None:\n    _close(Order())\n",
    )
    .only_old(1);
}
