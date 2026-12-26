//! `heki check --since <ref>` over what a change breaks where it does not edit: every report the
//! ref did not have fails the run, whichever file it is in, and `--locked-config` reads the
//! settings the ref has, so a change cannot loosen its own check.

mod common;

use common::Project;
use std::process::Command;

/// A Git repository with a project, whose `main` branch is what `--since` compares with.
struct Repo(Project);

impl Repo {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let r = Self(Project::new(&format!("since_regressions_{name}")));
        r.git(&["init", "-q", "-b", "main"]);
        r.edit(files);
        r.commit("base");
        r
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&self.0.dir)
            .output()
            .expect("run git");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {stderr}");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", message]);
    }

    /// Take the contents `HEAD` has for `file` out of the repository, as in a partial clone
    /// without its remote. Returns their place and what was there.
    fn lose(&self, file: &str) -> (std::path::PathBuf, Vec<u8>) {
        let blob = self.git(&["rev-parse", &format!("HEAD:{file}")]);
        let (dir, name) = blob.trim_end().split_at(2);
        let object = self.0.dir.join(".git/objects").join(dir).join(name);
        let kept = std::fs::read(&object).unwrap();
        std::fs::remove_file(&object).unwrap();
        (object, kept)
    }

    fn edit(&self, files: &[(&str, &str)]) -> &Self {
        for (path, text) in files {
            self.0.write(path, text);
        }
        self
    }

    fn since(&self, args: &[&str]) -> (i32, String, String) {
        let since = ["check", "--since", "HEAD", "--output-format", "concise"];
        self.0.heki(&[&since[..], args].concat())
    }

    /// `heki check --since HEAD` with `args` fails on the reports that start with `reports` and
    /// shows no other. Returns what it says on stderr.
    #[track_caller]
    fn fails_on(&self, args: &[&str], reports: &[&str]) -> String {
        let (code, stdout, stderr) = self.since(args);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert_eq!(stdout.lines().count(), reports.len(), "{stdout}");
        for (line, report) in stdout.lines().zip(reports) {
            assert!(line.starts_with(report), "{report}: {stdout}");
        }
        stderr
    }

    /// `heki check --since HEAD` with `args` shows nothing. Returns what it says on stderr.
    #[track_caller]
    fn passes(&self, args: &[&str]) -> String {
        let (code, stdout, stderr) = self.since(args);
        assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
        stderr
    }
}

const LOCKED: &[&str] = &["--locked-config"];

#[test]
fn a_cache_added_to_a_function_breaks_the_caller_that_changes_its_result() {
    let load = "def load(region: str) -> dict[str, str]:\n    return {\"region\": region}\n";
    let caller = "\
from defaults import load


def headers(region: str, token: str) -> dict[str, str]:
    found = load(region)
    found[\"Authorization\"] = token
    return found
";
    let r = Repo::new("cache", &[("defaults.py", load), ("caller.py", caller)]);
    let cached = format!("from functools import lru_cache\n\n\n@lru_cache\n{load}");
    r.edit(&[("defaults.py", &cached)]);
    r.fails_on(&[], &["caller.py:6:5: MUT114 [error]"]);
}

#[test]
fn a_deleted_early_return_makes_the_caller_always_wait() {
    let store = "\
import requests

CACHE = {}


def fetch(url):
    if url in CACHE:
        return CACHE[url]
    return requests.get(url, timeout=5)
";
    let caller = "\
from store import fetch


async def handler():
    return fetch(\"https://example.com\")
";
    let r = Repo::new(
        "early_return",
        &[("store.py", store), ("caller.py", caller)],
    );
    let deleted = store.replace("    if url in CACHE:\n        return CACHE[url]\n", "");
    r.edit(&[("store.py", &deleted)]);
    // `HEAD` had a heuristic report of the call, which is no report of an exact one.
    r.fails_on(&[], &["caller.py:5:12: EFF101 [error]"]);
    r.fails_on(&["--heuristic"], &["caller.py:5:12: EFF101 [error]"]);
}

const WORK: &str = "\
def work(items):
    for item in items:
        print(item)
";

const CALLS_WORK: &str = "\
from worker import work


def main():
    work([1, 2])
";

#[test]
fn a_yield_added_to_a_function_leaves_its_calls_without_effect() {
    let r = Repo::new("yield", &[("worker.py", WORK), ("caller.py", CALLS_WORK)]);
    r.edit(&[("worker.py", &format!("{WORK}        yield item\n"))]);
    r.fails_on(&[], &["caller.py:5:5: EFF116 [error]"]);
}

#[test]
fn a_new_exact_report_of_a_warning_rule_fails_only_since_a_ref() {
    let r = Repo::new(
        "warning_rule",
        &[("worker.py", WORK), ("caller.py", CALLS_WORK)],
    );
    r.edit(&[
        ("worker.py", &format!("{WORK}        yield item\n")),
        ("tests/test_work.py", CALLS_WORK),
    ]);
    let full = ["check", "--output-format", "concise"];
    let (code, stdout, stderr) = r.0.heki(&full);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert!(stdout.contains("caller.py:5:5: EFF116 [warning]"));

    // Neither one in test code nor one of a rule the configuration makes a warning fails it.
    let reports = [
        "caller.py:5:5: EFF116 [error]",
        "tests/test_work.py:5:5: EFF116 [warning]",
    ];
    r.fails_on(&[], &reports);
    r.edit(&[("heki.toml", "[lint.severity]\nEFF116 = \"warning\"\n")]);
    let (code, stdout, stderr) = r.since(&[]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    assert_eq!(stdout.matches("EFF116 [warning]").count(), 2, "{stdout}");
}

const LAYERS: &str = "\
[[import-boundaries]]
name = \"domain\"
importers = [\"app.domain.*\"]
forbid-imports = [\"app.web.*\"]

[[effect-boundaries]]
name = \"pure domain\"
scopes = [\"app.domain.*\"]
forbid = [\"nondeterminism\"]
";

#[test]
fn a_file_moved_unedited_into_another_layer_breaks_its_contracts() {
    let page = "\
import time

from app.web.views import render


def page():
    return render(), time.time()
";
    let r = Repo::new(
        "layers",
        &[
            ("heki.toml", LAYERS),
            ("app/__init__.py", ""),
            ("app/domain/__init__.py", ""),
            ("app/domain/model.py", "def model():\n    return 1\n"),
            ("app/web/__init__.py", ""),
            ("app/web/views.py", "def render():\n    return 1\n"),
            ("app/web/page.py", page),
        ],
    );
    r.git(&["mv", "app/web/page.py", "app/domain/page.py"]);
    let moved = [
        "app/domain/page.py:3:27: IMP201 [error]",
        "app/domain/page.py:7:22: EFF201 [error",
    ];
    r.fails_on(&[], &moved);
    r.commit("moved");
    // Once it is there, another move inside the layer breaks nothing.
    r.git(&["mv", "app/domain/page.py", "app/domain/pages.py"]);
    let stderr = r.passes(&[]);
    assert!(
        stderr.contains("2 report(s) were there at `HEAD`"),
        "{stderr}"
    );
}

#[test]
fn a_change_that_only_deletes_files_fails_on_what_it_breaks() {
    let own = "def get(url):\n    return url\n";
    let caller = "import requests\n\n\nasync def handler():\n    requests.get(\"/\")\n";
    let r = Repo::new("only_deleted", &[("requests.py", own), ("app.py", caller)]);
    r.passes(&[]);
    // The import names the library now.
    std::fs::remove_file(r.0.dir.join("requests.py")).unwrap();
    r.fails_on(&[], &["app.py:5:5: EFF101 [error]"]);

    // Two members give `util`, and one of them does not wait: without its manifest it is no member.
    let member = |name: &str| format!("[project]\nname = \"{name}\"\nversion = \"1\"\n");
    let waits = "import time\n\n\ndef pause():\n    time.sleep(1)\n";
    let r = Repo::new(
        "deleted_manifest",
        &[
            (
                "pyproject.toml",
                "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
            ),
            ("packages/a/pyproject.toml", &member("a")),
            ("packages/a/src/util/__init__.py", waits),
            ("packages/b/pyproject.toml", &member("b")),
            (
                "packages/b/src/util/__init__.py",
                "def pause():\n    return 1\n",
            ),
            (
                "app.py",
                "import util\n\n\nasync def handler():\n    util.pause()\n",
            ),
        ],
    );
    std::fs::remove_file(r.0.dir.join("packages/b/pyproject.toml")).unwrap();
    let (_, whole, _) = r.0.check(&["--output-format", "concise"]);
    assert!(whole.starts_with("app.py:5:5: EFF101"), "{whole}");
    r.fails_on(&[], &["app.py:5:5: EFF101 [error]"]);

    // Only a change of files that decide no report leaves nothing to analyze.
    r.git(&["checkout", "."]);
    r.edit(&[("notes.md", "new\n")]);
    let stderr = r.passes(&[]);
    assert_eq!(stderr, "No changed Python files since HEAD.\n");
}

/// A new blocking call and a comment that hides an error of a type checker.
const WAITS: &str = "\
import time


async def handler():
    time.sleep(1)
    return int(\"1\")  # type: ignore
";

const BLOCKED: &[&str] = &[
    "app.py:5:5: EFF101 [error]",
    "app.py:6:22: inline-suppression [error]",
];

const LOOSENED: &str = "\
[lint]
ignore = [\"EFF101\"]
inline-suppressions = \"allow\"
";

#[test]
fn a_locked_run_reads_the_configuration_of_the_ref() {
    let strict = "[lint]\nextend-select = [\"EFF105\"]\n";
    for (file, table) in [
        ("heki.toml", "[lint]"),
        (".heki.toml", "[lint]"),
        ("pyproject.toml", "[tool.heki.lint]"),
    ] {
        let text = |config: &str| config.replace("[lint]", table);
        let files = [("app.py", "x = 1\n"), (file, &text(strict))];
        let r = Repo::new(&format!("config_{}", file.replace('.', "_")), &files);
        r.edit(&[("app.py", WAITS), (file, &text(LOOSENED))]);
        let stderr = r.passes(&[]);
        let note = format!(
            "note: this change edits `{file}`, and the run uses the edited settings; `--locked-config` uses those of `HEAD`\n"
        );
        assert!(stderr.starts_with(&note), "{stderr}");
        let stderr = r.fails_on(LOCKED, BLOCKED);
        let note = format!(
            "note: the run uses the settings of `HEAD`; what this change does to `{file}` counts once it is merged\n"
        );
        assert!(stderr.starts_with(&note), "{stderr}");
        // The other name of the option, and a deleted configuration.
        r.fails_on(&["--config-from-base"], BLOCKED);
        std::fs::remove_file(r.0.dir.join(file)).unwrap();
        r.fails_on(LOCKED, BLOCKED);
        // Another configuration file that would come first.
        r.edit(&[("heki.toml", LOOSENED)]);
        r.fails_on(LOCKED, BLOCKED);
    }
}

#[test]
fn a_locked_run_reads_the_included_files_of_the_ref() {
    let r = Repo::new(
        "included",
        &[
            ("app/__init__.py", ""),
            ("app/core.py", "def now():\n    return 1\n"),
            ("heki.toml", "include = [\"rules/core.toml\"]\n"),
            (
                "rules/core.toml",
                "[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid = [\"nondeterminism\"]\n",
            ),
        ],
    );
    let core = "import time\n\n\ndef now():\n    return time.time()\n";
    let broken = ["app/core.py:5:12: EFF201 [error"];
    let forbids_less = "[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app.core\"]\nforbid = [\"blocking\"]\n";
    r.edit(&[("app/core.py", core), ("rules/core.toml", forbids_less)]);
    r.passes(&[]);
    let stderr = r.fails_on(LOCKED, &broken);
    assert!(stderr.contains("`rules/core.toml`"), "{stderr}");
    std::fs::remove_dir_all(r.0.dir.join("rules")).unwrap();
    r.edit(&[("heki.toml", "")]);
    r.passes(&[]);
    r.fails_on(LOCKED, &broken);
}

#[test]
fn a_locked_run_compares_with_the_baseline_of_the_ref() {
    let r = Repo::new(
        "baseline",
        &[
            ("app.py", "x = 1\n"),
            ("heki.toml", "baseline = \"heki-baseline.toml\"\n"),
        ],
    );
    let record = ["check", "--update-baseline"];
    let (code, _, stderr) = r.0.heki(&record);
    assert_eq!(code, 0, "{stderr}");
    r.commit("baseline");
    // The change records its own report in the baseline.
    let waits = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    r.edit(&[("app.py", waits)]);
    std::fs::remove_file(r.0.dir.join("heki-baseline.toml")).unwrap();
    let (code, _, stderr) = r.0.heki(&record);
    assert_eq!(code, 0, "{stderr}");
    r.passes(&[]);
    let stderr = r.fails_on(LOCKED, &["app.py:5:5: EFF101 [error]"]);
    assert!(stderr.contains("`heki-baseline.toml`"), "{stderr}");
}

#[test]
fn a_ref_without_settings_is_checked_with_the_defaults() {
    let r = Repo::new("introduced", &[("app.py", "x = 1\n")]);
    r.edit(&[
        ("app.py", WAITS),
        ("heki.toml", LOOSENED),
        ("ci/heki.toml", LOOSENED),
        ("b.toml", "version = 4\n"),
    ]);
    let stderr = r.fails_on(LOCKED, BLOCKED);
    let note = "note: `HEAD` has no heki configuration, so the run uses the default settings; what this change does to `heki.toml` counts once it is merged\n";
    assert!(stderr.starts_with(note), "{stderr}");
    // Files the command line names, which the ref does not have yet either.
    let named = ["--config", "ci/heki.toml", "--baseline", "b.toml"];
    let stderr = r.fails_on(&[LOCKED, &named].concat(), BLOCKED);
    assert!(
        stderr.contains("`b.toml`, `ci/heki.toml`, `heki.toml`"),
        "{stderr}"
    );
}

#[test]
fn a_locked_run_analyzes_what_the_change_hides_in_ignore_files() {
    let r = Repo::new(
        "ignored",
        &[
            ("app.py", "x = 1\n"),
            ("old/gone.py", WAITS),
            (".gitignore", "/build/\n/local.py\n"),
        ],
    );
    r.edit(&[
        ("app.py", WAITS),
        ("new.py", WAITS),
        ("build/made.py", WAITS),
        ("local.py", WAITS),
        (".hekiignore", "app.py\n/build/\n"),
        (".gitignore", "/build/\n/local.py\n/new.py\n"),
    ]);
    r.git(&["mv", "old/gone.py", "kept.py"]);
    let stderr = r.passes(&[]);
    assert!(
        stderr.contains("edits `.gitignore`, `.hekiignore`,"),
        "{stderr}"
    );
    // What the ref ignored stays out, and what it had is no new report under its new name, also
    // when the change ignores the old one.
    r.edit(&[(".hekiignore", "app.py\n/old/\n/build/\n")]);
    let new = ["new.py:5:5: EFF101", "new.py:6:22: inline-suppression"];
    let stderr = r.fails_on(LOCKED, &[BLOCKED, &new].concat());
    assert!(
        stderr.contains("1 report(s) were there at `HEAD`"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn a_locked_run_follows_the_links_of_the_ref() {
    use std::os::unix::fs::symlink;
    let outside = common::fresh_dir("since_regressions_outside");
    let shared = outside.join("shared.toml");
    std::fs::write(&shared, "[lint]\nignore = [\"EFF101\"]\n").unwrap();
    let r = Repo::new("links", &[("app.py", "x = 1\n"), ("conf/a.toml", "")]);
    let config = r.0.dir.join("heki.toml");
    let waits = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

    // One that leads to a file of the repository, and leads elsewhere after the change.
    symlink("conf/a.toml", &config).unwrap();
    r.commit("linked");
    r.edit(&[("app.py", waits), ("conf/b.toml", LOOSENED)]);
    std::fs::remove_file(&config).unwrap();
    symlink("conf/b.toml", &config).unwrap();
    r.passes(&[]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    // One that leaves the repository names a file no change of it can edit.
    r.git(&["checkout", "."]);
    std::fs::remove_file(&config).unwrap();
    symlink(&shared, &config).unwrap();
    r.commit("shared");
    r.edit(&[("app.py", waits)]);
    r.passes(LOCKED);
}

#[test]
fn a_locked_run_needs_a_ref_and_a_settings_change_of_heki_to_say_so() {
    let project = "[project]\nname = \"t\"\nversion = \"1\"\n\n[tool.heki.lint]\nextend-select = [\"EFF105\"]\n";
    let files = [("app.py", "x = 1\n"), ("pyproject.toml", project)];
    let r = Repo::new("notes", &files);
    let (code, _, stderr) = r.0.heki(&["check", "--locked-config"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("--since <REF>"), "{stderr}");
    // The project's name can make a directory a source root, its version changes no report.
    for (old, new, says_so) in [("\"1\"", "\"2\"", false), ("\"t\"", "\"u\"", true)] {
        r.edit(&[("pyproject.toml", &project.replace(old, new))]);
        for args in [&[][..], LOCKED] {
            let stderr = r.passes(args);
            let note = stderr.contains("settings") && stderr.contains("`pyproject.toml`");
            assert_eq!(note, says_so, "{new}: {stderr}");
        }
    }
}

/// Settings Git cannot read, as in a partial clone without its remote, are not settings the ref
/// does not have: the run ends rather than going on with the defaults.
#[test]
fn a_locked_run_ends_on_settings_git_cannot_read() {
    let contract =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.*\"]\nforbid = [\"sleep\"]\n";
    let files = [
        ("app.py", "x = 1\n"),
        ("heki.toml", contract),
        ("pytest.ini", "[pytest]\n"),
        (".hekiignore", "old.py\n"),
        ("other.py", "y = 1\n"),
    ];
    let r = Repo::new("unreadable", &files);
    r.edit(&[("app.py", "import time\n\n\ndef f():\n    time.sleep(1)\n")]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF201"]);

    // Also settings a run can do without, and whichever the disk has.
    for file in ["heki.toml", "pytest.ini", ".hekiignore", "other.py"] {
        let (object, kept) = r.lose(file);
        // The run takes a source the change leaves alone from the disk.
        if file == "other.py" {
            r.fails_on(LOCKED, &["app.py:5:5: EFF201"]);
        } else {
            let (code, _, stderr) = r.since(LOCKED);
            assert_eq!(code, 2, "{file}: {stderr}");
            let cause = format!("Git cannot read `{file}` of the commit `");
            assert!(stderr.contains(&cause), "{stderr}");
        }
        std::fs::write(&object, kept).unwrap();
    }

    // Text in no encoding heki reads.
    std::fs::write(r.0.dir.join("heki.toml"), [0xff, 0xfe, b'\n']).unwrap();
    r.commit("not text");
    r.edit(&[("heki.toml", contract)]);
    let (code, _, stderr) = r.since(LOCKED);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("cannot read the configuration file"),
        "{stderr}"
    );
}

/// A new blocking call in `app.py`.
const CALLS: &str = "import requests\n\n\nasync def handler():\n    requests.get(\"/\")\n";

#[test]
fn a_locked_run_leaves_out_what_the_ignore_files_of_the_ref_do() {
    let own = "def get(url):\n    return url\n";
    let r = Repo::new(
        "unhidden",
        &[
            ("app.py", "x = 1\n"),
            ("requests.py", own),
            (".hekiignore", "requests.py\n"),
        ],
    );
    r.edit(&[("app.py", CALLS)]);
    r.fails_on(&[], &["app.py:5:5: EFF101"]);
    // With the module in the project the call is no longer one of the library.
    std::fs::remove_file(r.0.dir.join(".hekiignore")).unwrap();
    r.passes(&[]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
}

/// An ignore file the change adds hides nothing, also one that hides itself from Git.
#[test]
fn an_ignore_file_git_does_not_track_is_new_to_a_locked_run() {
    let r = Repo::new("hides_itself", &[("app.py", "x = 1\n")]);
    r.edit(&[("app.py", CALLS), (".gitignore", "*\n")]);
    r.passes(&[]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    let r = Repo::new("new_directory", &[("app.py", "x = 1\n")]);
    r.edit(&[("new/made.py", CALLS), ("new/.hekiignore", "made.py\n")]);
    r.passes(&[]);
    // Also where the change deletes everything Git tracks in the directory.
    let own = "def get(url):\n    return url\n";
    let r = Repo::new("emptied", &[("app.py", CALLS), ("own/requests.py", own)]);
    r.edit(&[("pyproject.toml", "[tool.heki]\nsrc = [\".\", \"own\"]\n")]);
    r.commit("own");
    r.git(&["rm", "-q", "own/requests.py"]);
    r.edit(&[("own/.gitignore", "*\n")]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    let r = Repo::new("no_text", &[("app.py", "x = 1\n")]);
    r.edit(&[("new/made.py", CALLS)]);
    // Bytes that are no text leave the other lines in force.
    std::fs::write(r.0.dir.join("new/.hekiignore"), b"made.py\n#\xff\n").unwrap();
    r.passes(&[]);
    r.fails_on(LOCKED, &["new/made.py:5:5: EFF101"]);
    // A tool hides its cache from Git this way.
    r.edit(&[
        ("cache/made.py", CALLS),
        ("cache/.gitignore", "# By a tool.\n*\n"),
    ]);
    r.fails_on(LOCKED, &["new/made.py:5:5: EFF101"]);
}

#[test]
fn a_locked_run_leaves_no_files_behind() {
    let r = Repo::new("temporary", &[("app.py", "x = 1\n")]);
    r.edit(&[("app.py", CALLS), (".hekiignore", "app.py\n")]);
    let temporary = common::fresh_dir("since_regressions_temporary_files");
    let out = (common::heki_command().current_dir(&r.0.dir))
        .args(["check", "--since", "HEAD", "--locked-config"])
        .envs(["TMPDIR", "TMP", "TEMP"].map(|name| (name, &temporary)))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    let left: Vec<_> = std::fs::read_dir(&temporary).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_locked_run_finds_the_files_of_a_directory_it_is_given_as_any_run_does() {
    let r = Repo::new("hidden", &[(".hidden/app.py", "x = 1\n")]);
    r.edit(&[
        (".hidden/app.py", CALLS),
        (".hidden/.hekiignore", "app.py\n"),
    ]);
    let args = [&[".hidden"][..], LOCKED].concat();
    r.fails_on(&args, &[".hidden/app.py:5:5: EFF101"]);
}

/// What Git ignored before the change is on both sides, also where heki analyzes it.
#[test]
fn a_file_git_ignored_at_the_ref_is_not_new_to_a_locked_run() {
    let r = Repo::new(
        "ignored_before",
        &[
            (
                "app.py",
                "import made\n\n\nasync def handler():\n    made.pause()\n",
            ),
            (".gitignore", "/made.py\n"),
            (".ignore", "!/made.py\n"),
        ],
    );
    r.edit(&[(
        "made.py",
        "import time\n\n\ndef pause():\n    time.sleep(1)\n",
    )]);
    r.edit(&[(".hekiignore", "other.py\n")]);
    let stderr = r.passes(LOCKED);
    assert!(stderr.contains("1 report(s) were there"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_locked_run_takes_ignore_files_and_sources_through_links() {
    use std::os::unix::fs::symlink;
    let r = Repo::new(
        "linked_ignores",
        &[
            ("app.py", "x = 1\n"),
            ("patterns", "other.py\n"),
            (
                "made.template",
                "import slow\n\n\nasync def handler():\n    slow.pause()\n",
            ),
            ("slow.py", "def pause():\n    return None\n"),
        ],
    );
    symlink("patterns", r.0.dir.join(".hekiignore")).unwrap();
    symlink("made.template", r.0.dir.join("made.py")).unwrap();
    r.commit("linked");
    r.edit(&[("app.py", CALLS), ("patterns", "app.py\nmade.py\n")]);
    r.edit(&[(
        "slow.py",
        "import time\n\n\ndef pause():\n    time.sleep(1)\n",
    )]);
    r.passes(&[]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101", "made.py:5:5: EFF101"]);

    // One for several repositories, beside them, and two that lead nowhere.
    let shared = common::fresh_dir("since_regressions_shared").join("ignored");
    std::fs::write(&shared, "requests.py\n").unwrap();
    let own = "def get(url):\n    return url\n";
    let r = Repo::new(
        "shared_ignores",
        &[("app.py", "x = 1\n"), ("requests.py", own)],
    );
    symlink(&shared, r.0.dir.join(".hekiignore")).unwrap();
    symlink("nowhere", r.0.dir.join(".ignore")).unwrap();
    symlink("heki.toml", r.0.dir.join("heki.toml")).unwrap();
    r.commit("linked");
    r.edit(&[("app.py", CALLS)]);
    std::fs::remove_dir_all(r.0.dir.join(".git/info")).unwrap();
    r.fails_on(&[], &["app.py:5:5: EFF101"]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
}

#[cfg(unix)]
#[test]
fn a_locked_run_reads_a_file_whatever_its_name() {
    let r = Repo::new(
        "names",
        &[("app.py", "x = 1\n"), ("a\nb/.gitignore", "made.py\n")],
    );
    r.edit(&[("a\nb/made.py", CALLS), ("a\nb/.gitignore", "")]);
    r.passes(LOCKED);
}

/// The change edits only the file a module is a link to.
#[cfg(unix)]
#[test]
fn a_change_of_what_a_module_leads_to_is_one_of_the_module() {
    let r = Repo::new(
        "led_to",
        &[
            ("helper.txt", "def pause():\n    return 1\n"),
            (
                "app.py",
                "import waits\n\n\nasync def handler():\n    waits.pause()\n",
            ),
        ],
    );
    std::os::unix::fs::symlink("helper.txt", r.0.dir.join("waits.py")).unwrap();
    r.commit("linked");
    r.edit(&[(
        "helper.txt",
        "import time\n\n\ndef pause():\n    time.sleep(1)\n",
    )]);
    for args in [&[][..], LOCKED] {
        r.fails_on(args, &["app.py:5:5: EFF101"]);
    }
}

#[test]
fn a_locked_run_takes_the_manifests_of_the_ref() {
    let project = "[project]\nname = \"pkg\"\nversion = \"1\"\n";
    let r = Repo::new(
        "manifests",
        &[
            ("pyproject.toml", project),
            ("heki.toml", "[lint]\nextend-select = [\"IMP107\"]\n"),
            ("pkg/__init__.py", ""),
            ("pkg/api.py", "def run():\n    return 1\n"),
        ],
    );
    assert_eq!(r.0.heki(&["snapshot", "--write"]).0, 0);
    r.commit("snapshot");
    std::fs::remove_file(r.0.dir.join("pkg/api.py")).unwrap();
    let (code, stdout, stderr) = r.since(LOCKED);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.contains("IMP107 [error]"), "{stdout}");
    // A build that makes extension modules may still give it.
    let builds = format!("[build-system]\nrequires = [\"cython\"]\n\n{project}");
    r.edit(&[("pyproject.toml", &builds)]);
    let (code, unlocked, stderr) = r.since(&[]);
    assert_eq!(code, 0, "{unlocked}{stderr}");
    let (code, locked, stderr) = r.since(LOCKED);
    assert_eq!((code, locked), (1, stdout), "{stderr}");

    // A run that takes the analysis of the one before looks at the same manifests.
    let cache = common::fresh_dir("since_regressions_cache");
    let args = ["check", "--since", "HEAD", "--locked-config"];
    r.edit(&[("pyproject.toml", project)]);
    r.0.heki_incrementally(&cache, &args);
    r.edit(&[("pyproject.toml", &builds), ("pkg/__init__.py", "x = 1\n")]);
    let ((code, _, stderr), way) = r.0.heki_incrementally(&cache, &args);
    assert_eq!(
        (code, way.starts_with("warm")),
        (1, true),
        "{way}: {stderr}"
    );
}

#[test]
fn a_locked_run_keeps_a_package_whose_manifest_the_change_deletes() {
    let waits = "import time\n\n\ndef pause():\n    time.sleep(1)\n";
    let r = Repo::new(
        "locked_manifest",
        &[
            (
                "pyproject.toml",
                "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
            ),
            (
                "packages/a/pyproject.toml",
                "[project]\nname = \"a\"\nversion = \"1\"\n",
            ),
            ("packages/a/src/util/__init__.py", waits),
            ("app.py", "x = 1\n"),
        ],
    );
    r.edit(&[(
        "app.py",
        "import util\n\n\nasync def handler():\n    util.pause()\n",
    )]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
    std::fs::remove_file(r.0.dir.join("packages/a/pyproject.toml")).unwrap();
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
}

/// A build file the change adds says nothing in a locked run, as the note on it states.
#[test]
fn a_locked_run_leaves_out_a_build_file_the_change_adds() {
    let project = "[build-system]\nrequires = [\"setuptools\"]\n\
         build-backend = \"setuptools.build_meta\"\n[project]\nname = \"acme\"\nversion = \"1\"\n";
    let r = Repo::new(
        "added_build_file",
        &[
            ("pyproject.toml", project),
            ("src/acme/__init__.py", ""),
            ("tools/__init__.py", ""),
            ("tools/dev.py", "x = 1\n"),
        ],
    );
    r.edit(&[
        ("src/acme/__init__.py", "import tools.dev\n"),
        ("setup.cfg", "[options]\npackages = find:\n"),
    ]);
    let reports = |more: &[&str]| {
        let args = [
            "check",
            "--since",
            "HEAD",
            "--select",
            "IMP104",
            "--heuristic",
        ];
        let (_, out, stderr) = r.0.heki(&[&args[..], more].concat());
        assert!(out.contains("IMP104"), "{out}{stderr}");
        out.contains("unread build: `setup.cfg`")
    };
    assert!(reports(&[]));
    assert!(!reports(LOCKED));
}

/// A project file the change adds beside code of the ref changes nothing in a locked run.
#[test]
fn a_locked_run_leaves_out_a_project_file_added_beside_old_code() {
    let r = Repo::new(
        "added_project_file",
        &[
            ("heki.toml", "[lint]\nextend-select = [\"IMP107\"]\n"),
            ("src/pkg/__init__.py", ""),
            ("src/pkg/api.py", "def run():\n    return 1\n"),
        ],
    );
    std::fs::remove_file(r.0.dir.join("pyproject.toml")).unwrap();
    assert_eq!(r.0.heki(&["snapshot", "--write"]).0, 0);
    r.commit("a snapshot and no project file");
    std::fs::remove_file(r.0.dir.join("src/pkg/api.py")).unwrap();
    let (code, locked, stderr) = r.since(LOCKED);
    assert_eq!(code, 1, "{locked}{stderr}");
    r.edit(&[(
        "pyproject.toml",
        "[build-system]\nrequires = [\"cython\"]\n",
    )]);
    assert_eq!(r.since(&[]).0, 0);
    let (code, stdout, stderr) = r.since(LOCKED);
    assert_eq!((code, stdout), (1, locked), "{stderr}");
}

/// The first manifest of a member counts in a locked run only when its directory is new as well.
#[test]
fn a_locked_run_names_the_first_manifest_of_an_old_directory() {
    let util = "import time\n\n\ndef pause():\n    time.sleep(1)\n";
    let manifest = "[project]\nname = \"a\"\nversion = \"1\"\n";
    let app = "import util\n\n\nasync def handler():\n    util.pause()\n";
    let root = (
        "pyproject.toml",
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    );
    let r = Repo::new(
        "first_manifest",
        &[
            root,
            ("app.py", app),
            ("packages/a/src/util/__init__.py", util),
        ],
    );
    r.edit(&[("packages/a/pyproject.toml", manifest)]);
    r.fails_on(&[], &["app.py:5:5: EFF101"]);
    let stderr = r.passes(LOCKED);
    assert!(
        stderr.contains("what this change does to `packages/a/pyproject.toml` counts"),
        "{stderr}"
    );

    // A file of that name was there, and no code.
    let r = Repo::new(
        "file_for_package",
        &[root, ("app.py", app), ("packages/a", "notes\n")],
    );
    std::fs::remove_file(r.0.dir.join("packages/a")).unwrap();
    r.edit(&[
        ("packages/a/pyproject.toml", manifest),
        ("packages/a/src/util/__init__.py", util),
    ]);
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
}

#[test]
fn a_change_of_the_workspace_members_is_one_of_the_settings() {
    let workspace = |members: &str| format!("[tool.uv.workspace]\nmembers = [{members}]\n");
    let r = Repo::new(
        "workspace_members",
        &[
            ("pyproject.toml", &workspace("\"packages/*\"")),
            (
                "packages/a/pyproject.toml",
                "[project]\nname = \"a\"\nversion = \"1\"\n",
            ),
            (
                "packages/a/src/util/__init__.py",
                "import time\n\n\ndef pause():\n    time.sleep(1)\n",
            ),
            ("app.py", "x = 1\n"),
        ],
    );
    r.edit(&[
        (
            "app.py",
            "import util\n\n\nasync def handler():\n    util.pause()\n",
        ),
        ("pyproject.toml", &workspace("")),
    ]);
    let edits = "note: this change edits `pyproject.toml`, and the run uses the edited settings";
    let stderr = r.passes(&[]);
    assert!(stderr.starts_with(edits), "{stderr}");
    let stderr = r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);
    assert!(
        stderr.contains("what this change does to `pyproject.toml` counts"),
        "{stderr}"
    );
}

/// Its name is not the one Git lists as changed.
#[cfg(unix)]
#[test]
fn a_linked_file_that_does_not_decode_any_more_fails_the_run() {
    let r = Repo::new("linked_source", &[("made.template", "x = 1\n")]);
    std::os::unix::fs::symlink("made.template", r.0.dir.join("made.py")).unwrap();
    r.commit("linked");
    std::fs::write(r.0.dir.join("made.template"), b"x = '\xff'\n").unwrap();
    r.fails_on(&[], &["made.py:1:1: invalid-syntax"]);
}

#[cfg(unix)]
#[test]
fn a_locked_run_keeps_a_package_whose_manifest_is_a_link() {
    let waits = "import time\n\n\ndef pause():\n    time.sleep(1)\n";
    let r = Repo::new(
        "linked_manifest",
        &[
            (
                "pyproject.toml",
                "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
            ),
            (
                "packages/a/project.toml",
                "[project]\nname = \"a\"\nversion = \"1\"\n",
            ),
            ("packages/a/src/util/__init__.py", waits),
            ("app.py", "x = 1\n"),
        ],
    );
    let calls = "import util\n\n\nasync def handler():\n    util.pause()\n";
    let manifest = r.0.dir.join("packages/a/pyproject.toml");
    let target = r.0.dir.join("packages/a/project.toml");

    // To a file outside the repository.
    let outside = common::fresh_dir("since_regressions_manifest").join("project.toml");
    std::fs::copy(&target, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &manifest).unwrap();
    r.commit("linked to a file outside");
    r.edit(&[("app.py", calls)]);
    std::fs::remove_file(&manifest).unwrap();
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    std::os::unix::fs::symlink("project.toml", &manifest).unwrap();
    r.edit(&[("app.py", "x = 1\n")]).commit("linked");
    r.edit(&[("app.py", calls)]);
    std::fs::remove_file(&target).unwrap();
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    // The ref has the package too. A link to itself is no manifest.
    r.git(&["checkout", "-q", "packages"]);
    std::fs::create_dir_all(r.0.dir.join("packages/b")).unwrap();
    std::os::unix::fs::symlink("pyproject.toml", r.0.dir.join("packages/b/pyproject.toml"))
        .unwrap();
    r.commit("called");
    std::fs::remove_file(&target).unwrap();
    let stderr = r.passes(LOCKED);
    assert!(stderr.contains("1 report(s) were there"), "{stderr}");

    // Git cannot read where the link leads.
    r.git(&["rm", "-q", "packages/a/pyproject.toml"]);
    r.lose("packages/a/pyproject.toml");
    let (code, _, stderr) = r.since(LOCKED);
    let cause = "Git cannot read `packages/a/pyproject.toml` of the commit `";
    assert_eq!((code, stderr.contains(cause)), (2, true), "{stderr}");
}

/// A manifest an ignore file leaves out does not make a directory without modules a package.
#[test]
fn a_locked_run_looks_for_packages_as_any_run_does() {
    let r = Repo::new(
        "data_directory",
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"pkg\"\nversion = \"1\"\n",
            ),
            ("heki.toml", "[lint]\nextend-select = [\"IMP107\"]\n"),
            ("pkg/__init__.py", ""),
            ("pkg/api/__init__.py", "def run():\n    return 1\n"),
            ("pkg/api/pyproject.toml", ""),
            (".hekiignore", "/pkg/api/pyproject.toml\n"),
        ],
    );
    assert_eq!(r.0.heki(&["snapshot", "--write"]).0, 0);
    r.commit("snapshot");
    std::fs::remove_file(r.0.dir.join("pkg/api/__init__.py")).unwrap();
    let unlocked = r.since(&[]);
    assert_eq!(unlocked.0, 1, "{unlocked:?}");
    assert_eq!(r.since(LOCKED), unlocked);

    // The change takes the snapshot away as well.
    std::fs::remove_file(r.0.dir.join(".heki-summary-snapshot.json")).unwrap();
    let stderr = r.passes(&[]);
    let note = "note: this change edits `.heki-summary-snapshot.json`, and the run uses";
    assert!(stderr.contains(note), "{stderr}");
    assert_eq!(r.since(LOCKED).1, unlocked.1);
}

/// A contract that names a function the run does not find is an error only when the run covers
/// the project, which the ignore files decide.
#[test]
fn a_locked_run_covers_the_project_by_the_ignore_files_of_the_ref() {
    let contract =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.run\"]\nforbid = [\"sleep\"]\n";
    let r = Repo::new(
        "coverage",
        &[
            ("heki.toml", contract),
            ("src/app.py", "def run():\n    return 1\n"),
            ("tool.py", "x = 1\n"),
            (".hekiignore", "/tool.py\n"),
        ],
    );
    r.edit(&[("src/app.py", "def start():\n    return 1\n")]);
    let args = [&["src"][..], LOCKED].concat();
    let (code, before, stderr) = r.since(&args);
    assert_eq!(code, 1, "{before}{stderr}");
    std::fs::remove_file(r.0.dir.join(".hekiignore")).unwrap();
    assert_eq!(r.since(&["src"]).0, 0);
    let (code, stdout, stderr) = r.since(&args);
    assert_eq!((code, stdout), (1, before), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_locked_run_finds_the_settings_by_the_paths_of_the_ref() {
    use std::os::unix::fs::symlink;
    let contract =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.*\"]\nforbid = [\"sleep\"]\n";
    let waits = "import time\n\n\ndef f():\n    time.sleep(1)\n";
    let reports = ["app.py:5:5: EFF201"];

    // A directory that the change makes a link back to the top.
    let r = Repo::new(
        "linked_dir",
        &[("app.py", "x = 1\n"), ("ci/settings.toml", contract)],
    );
    r.edit(&[("app.py", waits), ("settings.toml", "")]);
    std::fs::remove_dir_all(r.0.dir.join("ci")).unwrap();
    symlink(".", r.0.dir.join("ci")).unwrap();
    r.fails_on(
        &[LOCKED, &["--config", "ci/settings.toml"]].concat(),
        &reports,
    );

    // One above the repository, which has a file of the same name.
    let outside = common::fresh_dir("since_regressions_above");
    let shared = outside.join("shared.toml");
    std::fs::write(&shared, contract).unwrap();
    let r = Repo::new("above", &[("app.py", "x = 1\n"), ("shared.toml", "")]);
    r.edit(&[("app.py", waits)]);
    let name = outside.file_name().unwrap().display();
    let up = format!("../{name}/shared.toml");
    r.fails_on(&[LOCKED, &["--config", &up]].concat(), &reports);
    // Included in two ways.
    symlink(".", outside.join("again")).unwrap();
    let twice = format!("include = [\"{up}\", \"../{name}/again/shared.toml\"]\n");
    r.edit(&[("app.py", "x = 1\n"), ("heki.toml", &twice)]);
    r.commit("twice");
    let (code, _, stderr) = r.since(LOCKED);
    let entry = "/again/shared.toml";
    assert_eq!((code, stderr.contains(entry)), (2, true), "{stderr}");

    // An included file that the change makes a link to the file that includes it.
    let main = "include = [\"rules.toml\"]\n";
    let files = [
        ("app.py", "x = 1\n"),
        ("heki.toml", main),
        ("rules.toml", contract),
    ];
    let r = Repo::new("linked_include", &files);
    r.edit(&[("app.py", waits)]);
    std::fs::remove_file(r.0.dir.join("rules.toml")).unwrap();
    symlink("heki.toml", r.0.dir.join("rules.toml")).unwrap();
    assert_eq!(r.since(&[]).0, 2);
    r.fails_on(LOCKED, &reports);
    // The ref may write one path in two ways.
    r.git(&["checkout", "rules.toml"]);
    let twice = "include = [\"rules.toml\", \"ci/../rules.toml\"]\n";
    r.edit(&[("app.py", "x = 1\n"), ("heki.toml", twice)]);
    r.commit("twice");
    let (code, _, stderr) = r.since(LOCKED);
    assert_eq!(
        (code, stderr.contains("ci/../rules.toml")),
        (2, true),
        "{stderr}"
    );
}

/// Links the ref has already, to a directory and to a file by its whole path.
#[cfg(unix)]
#[test]
fn a_locked_run_follows_links_as_any_run_does() {
    use std::os::unix::fs::symlink;
    let contract =
        "[[effect-boundaries]]\nname = \"b\"\nscopes = [\"app.*\"]\nforbid = [\"sleep\"]\n";
    let waits = "import time\n\n\ndef f():\n    time.sleep(1)\n";
    let reports = ["app.py:5:5: EFF201"];

    let r = Repo::new(
        "parent_of_link",
        &[
            ("app.py", "x = 1\n"),
            ("heki.toml", "include = [\"ci/../rules.toml\"]\n"),
            ("rules.toml", ""),
            ("dir/rules.toml", contract),
            ("dir/ci/notes.md", ""),
        ],
    );
    symlink("dir/ci", r.0.dir.join("ci")).unwrap();
    r.commit("linked");
    r.edit(&[("app.py", waits)]);
    r.fails_on(&[], &reports);
    r.fails_on(LOCKED, &reports);

    let r = Repo::new(
        "whole_path",
        &[("app.py", "x = 1\n"), ("rules.toml", contract)],
    );
    symlink(r.0.dir.join("rules.toml"), r.0.dir.join("heki.toml")).unwrap();
    r.commit("linked");
    r.edit(&[("app.py", waits)]);
    r.fails_on(LOCKED, &reports);
    // By way of a link outside the repository.
    let outside = common::fresh_dir("since_regressions_way_back").join("heki.toml");
    symlink(r.0.dir.join("rules.toml"), &outside).unwrap();
    std::fs::remove_file(r.0.dir.join("heki.toml")).unwrap();
    symlink(&outside, r.0.dir.join("heki.toml")).unwrap();
    r.edit(&[("app.py", "x = 1\n")]).commit("by way of");
    r.edit(&[("app.py", waits)]);
    r.fails_on(LOCKED, &reports);
    // The change edits the file the settings lead to.
    r.edit(&[("rules.toml", "")]);
    let stderr = r.passes(&[]);
    let note = "note: this change edits `rules.toml`, and the run uses the edited settings";
    assert!(stderr.contains(note), "{stderr}");
    r.fails_on(LOCKED, &reports);
}

/// Every file that holds settings heki reads is named, and no edit of another part of
/// `pyproject.toml`.
#[test]
fn a_run_names_every_settings_file_the_change_edits() {
    let project = "[project]\nname = \"t\"\n";
    let r = Repo::new(
        "named",
        &[("app.py", "x = 1\n"), ("pyproject.toml", project)],
    );
    let excludes = format!("{project}\n[tool.ruff]\nextend-exclude = [\"old\"]\n");
    r.edit(&[
        ("app.py", CALLS),
        ("pytest.ini", "[pytest]\npython_files = app.py\n"),
        ("pyproject.toml", &excludes),
    ]);
    let (_, _, stderr) = r.since(&[]);
    let note = "note: this change edits `pyproject.toml`, `pytest.ini`, and the run uses";
    assert!(stderr.contains(note), "{stderr}");
    r.fails_on(LOCKED, &["app.py:5:5: EFF101"]);

    // The same value for another tool.
    let of = |tool: &str| format!("{project}\n[tool.{tool}]\nexclude = []\n");
    let r = Repo::new(
        "other_table",
        &[("app.py", "x = 1\n"), ("pyproject.toml", &of("heki"))],
    );
    r.edit(&[("app.py", CALLS), ("pyproject.toml", &of("ruff"))]);
    let stderr = r.fails_on(&[], &["app.py:5:5: EFF101"]);
    assert!(stderr.contains("edits `pyproject.toml`"), "{stderr}");
}

/// The first file below `testpaths` ends the search of the whole project for `python_files`: the
/// reports a module of the application had none of as test code, or only as warnings, are new.
#[test]
fn the_first_file_testpaths_find_makes_production_code_of_the_other_files() {
    let ini = "[pytest]\npython_files = check_*.py\ntestpaths = suite\n";
    let sorts = "\n\ndef ordered(values: list[int]) -> list[int]:\n    list(values).sort()\n    return values\n";
    let app = format!("{CALLS}{sorts}");
    let files = [
        ("pytest.ini", ini),
        ("app/__init__.py", ""),
        ("app/check_io.py", &app),
    ];
    let r = Repo::new("testpaths", &files);
    let reports = [
        "app/check_io.py:5:5: EFF101 ",
        "app/check_io.py:9:5: MUT119 [error]",
    ];
    r.edit(&[("suite/README.md", "")]);
    r.fails_on(&["--no-cache"], &reports);
    r.edit(&[("suite/check_db.py", "")]);
    for args in [&["--no-cache"][..], &[], &[]] {
        r.fails_on(args, &reports);
    }
    r.commit("the suite");
    r.passes(&[]);
}

/// The workspace and build tables decide the names of modules and which files are shipped.
#[test]
fn a_run_names_an_edit_of_each_workspace_and_build_table() {
    let project = "[project]\nname = \"t\"\n";
    let r = Repo::new(
        "tables",
        &[("app.py", "x = 1\n"), ("pyproject.toml", project)],
    );
    for (table, is_named) in [
        ("[tool.uv.workspace]\nmembers = [\"packages/*\"]", true),
        ("[tool.pdm.workspace]\nmembers = [\"packages/*\"]", true),
        ("[tool.hatch.envs.dev]\nworkspace.members = [\"lib\"]", true),
        (
            "[tool.hatch.build.targets.wheel]\nsources = [\"lib\"]",
            true,
        ),
        ("[tool.setuptools.package-dir]\n\"\" = \"lib\"", true),
        ("[tool.uv.build-backend.data]\npurelib = \"lib\"", true),
        ("[tool.setuptools]\npackages = [\"pkg\"]", true),
        ("[tool.setuptools]\npy-modules = [\"app\"]", true),
        ("[tool.flit.module]\nname = \"pkg\"", true),
        ("[tool.hatch.version]\npath = \"app.py\"", false),
        ("[tool.pdm.scripts]\nstart = \"app.py\"", false),
        ("[tool.uv.sources]\nlib = { path = \"lib\" }", false),
    ] {
        r.edit(&[
            ("app.py", "x = 2\n"),
            ("pyproject.toml", &format!("{project}\n{table}\n")),
        ]);
        let stderr = r.passes(&[]);
        assert_eq!(
            stderr.contains("this change edits `pyproject.toml`"),
            is_named,
            "{table}: {stderr}"
        );
    }
}

/// A table with a `{name}` segment is judged at the ref with the domains the ref has: an edit of
/// the code or of the settings beside it, and a domain the change adds, bring only reports of
/// their own.
#[test]
fn a_table_with_a_name_has_the_domains_of_the_ref() {
    let model = "class State:\n    value = 0\n";
    let table = "[[write-owners]]
name = \"domain-state\"
targets = [\"org.{domain}.model.State.*\"]
allowed-writers = [\"org.{domain}.store.*\"]
";
    let writes = |domain: &str| {
        format!(
            "from org.{domain}.model import State\n\n\ndef put(state: State) -> None:\n    state.value = 1\n"
        )
    };
    let r = Repo::new(
        "names",
        &[
            ("heki.toml", table),
            ("org/d00/model.py", model),
            ("org/d01/model.py", model),
            ("org/d00/store.py", &writes("d01")),
        ],
    );
    r.passes(&[]);
    r.edit(&[("org/d00/util.py", "x = 1\n")]).passes(&[]);
    // The old violation moves with the table and stays old.
    r.edit(&[("heki.toml", &format!("# the domains\n\n{table}"))]);
    r.passes(&[]);
    r.edit(&[
        ("org/d02/model.py", model),
        ("org/d02/store.py", &writes("d02")),
    ]);
    r.passes(&[]);
    r.edit(&[("org/d01/store.py", &writes("d02"))]);
    let new = ["org/d01/store.py:5:5: MUT201"];
    r.fails_on(&[], &new);
    r.fails_on(LOCKED, &new);
}

/// A guarded entry whose name has no value fails a run over the changes as it fails a whole one,
/// though the table stands for no contract and no file changed.
#[test]
fn a_table_whose_names_have_no_value_fails_a_run_over_the_changes() {
    let table = "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.*\"]\n";
    let r = Repo::new("no_values", &[("heki.toml", table), ("app.py", "")]);
    for args in [&["check"][..], &["check", "--since", "HEAD"]] {
        let (code, _, err) = r.0.heki(args);
        assert_eq!(code, 1, "{args:?}: {err}");
        let told = "`targets` entry `org.{domain}.model.State.*` of write-owners `state` (from heki.toml:3; contract at heki.toml:1) holds `{domain}`, which has no value in the analyzed files";
        assert!(err.contains(told), "{args:?}: {err}");
    }
}
