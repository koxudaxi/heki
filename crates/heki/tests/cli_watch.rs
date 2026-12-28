//! `heki check --watch`: incremental re-checks of changed files and their callers, deletions,
//! syntax errors, and configuration reloads (`HEKI_WATCH_MAX_RUNS` ends the session).

mod common;

use common::Project;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

fn wait_for(rx: &Receiver<String>, needle: &str) -> Vec<String> {
    let mut seen = Vec::new();
    loop {
        let line = rx
            .recv_timeout(common::HANG)
            .unwrap_or_else(|e| panic!("no `{needle}` ({e}) in {seen:#?}"));
        let hit = line.contains(needle);
        seen.push(line);
        if hit {
            return seen;
        }
    }
}

#[test]
fn watch_rechecks_changed_files_and_affected_callers() {
    let p = Project::new("watch");
    p.write("pkg/__init__.py", "")
        .write("pkg/util.py", "def helper():\n    return 1\n")
        .write(
            "pkg/api.py",
            "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n",
        );
    let mut child = common::heki_command()
        .args([
            "check",
            "--heuristic",
            "--watch",
            "--output-format",
            "concise",
        ])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "4")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    // `helper` starts blocking: `handler` in another file is re-checked.
    p.write(
        "pkg/util.py",
        "import time\n\n\ndef helper():\n    time.sleep(1)\n",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    std::fs::remove_file(p.dir.join("pkg/api.py")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    // A syntax error is a report of its own, as in `heki check`.
    p.write("pkg/util.py", "def helper(:\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    // A new configuration file reloads the workspace; the syntax error is still reported.
    p.write("heki.toml", "[lint]\nignore = [\"EFF101\"]\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("pkg/api.py:5:5: EFF101 [error] "),
        "the re-check printed the caller's diagnostic:\n{stdout}"
    );
    assert_eq!(
        stdout
            .matches("pkg/util.py:1:12: invalid-syntax [error] syntax error")
            .count(),
        2,
        "{stdout}"
    );
}

#[test]
fn watch_exits_with_the_last_reports_status() {
    let p = Project::new("watch_status");
    p.write(
        "a.py",
        "def f(items):\n    x = []\n    for i in items:\n        x = x + [i]\n    return x\n",
    );
    let out = common::heki_command()
        .args([
            "check",
            "--heuristic",
            "--extend-select",
            "OPT101",
            "--watch",
            "--fix",
            "--output-format",
            "json",
        ])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    // A warning is reported without failing the run, as in `heki check`.
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("`--fix`, `--diff`, and `--update-baseline`")
    );
    let diags: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(diags[0]["rule_code"], "OPT101");
    assert_eq!(diags[0]["severity"], "warning");
    let watch_status = |args: &[&str]| {
        common::heki_command()
            .args([
                "check",
                "--heuristic",
                "--extend-select",
                "OPT101",
                "--watch",
            ])
            .args(args)
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(watch_status(&["--fail-on", "warning"]), Some(1));
    p.write("heki.toml", "[lint]\nfail-on = \"warning\"\n");
    assert_eq!(watch_status(&[]), Some(1));
    assert_eq!(watch_status(&["--fail-on", "error"]), Some(0));
    // As in `heki check`, an exact error fails the last report, and a heuristic report of an
    // error rule is a warning.
    p.write(
        "blocking.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    assert_eq!(watch_status(&["--fail-on", "error"]), Some(1));
    std::fs::remove_file(p.dir.join("blocking.py")).unwrap();
    p.write(
        "maybe.py",
        "import time\n\n\ndef pause(seconds: float) -> None:\n    if seconds > 0:\n        time.sleep(seconds)\n\n\nasync def handler(seconds: float) -> None:\n    pause(seconds)\n",
    );
    assert_eq!(watch_status(&["--fail-on", "error"]), Some(0));
    assert_eq!(watch_status(&[]), Some(1));
    // Invalid configuration is reported before watching starts.
    p.write("heki.toml", "[lint]\nselect = [\"NOPE1\"]\n");
    let out = common::heki_command()
        .args(["check", "--heuristic", "--watch"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

/// A walking `import-boundaries` contract whose rules are ignored is never read: with only `IMP101`
/// reading the import facts, an edit changing imports re-checks the file without the contract,
/// whose invalid pattern `heki check` does not read either.
#[test]
fn watch_reads_no_walking_contract_its_rules_do_not_judge() {
    let p = Project::new("watch_unjudged_import_walks");
    p.write(
        "heki.toml",
        "[lint]\nselect = [\"IMP101\"]\nignore = [\"IMP2\"]\n\n[[import-boundaries]]\nreach = \"all\"\nforbid-imports = [\"[\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/app.py", "def run():\n    return 1\n");
    assert_eq!(p.check(&[]).0, 0);
    let (child, rx) = spawn_watch(&p, &[], "1");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    p.write(
        "pkg/app.py",
        "import json\n\n\ndef run():\n    return json\n",
    );
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `heki check --heuristic --fail-on warning --watch <args>` (as `Project::check` runs it) with
/// `HEKI_WATCH_MAX_RUNS=<max_runs>`; stderr lines arrive on the channel.
fn spawn_watch(
    p: &Project,
    args: &[&str],
    max_runs: &str,
) -> (std::process::Child, Receiver<String>) {
    let heuristic = ["--heuristic", "--fail-on", "warning"];
    spawn_watch_with(p, &[&heuristic, args].concat(), max_runs)
}

fn spawn_watch_with(
    p: &Project,
    args: &[&str],
    max_runs: &str,
) -> (std::process::Child, Receiver<String>) {
    let mut child = common::heki_command()
        .args(["check", "--watch"])
        .args(args)
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", max_runs)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stderr = child.stderr.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
        }
    });
    (child, rx)
}

#[test]
fn watch_full_output_idle_polls_and_a_clean_exit() {
    let p = Project::new("watch_full");
    p.write(
        "a.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    let (child, rx) = spawn_watch(&p, &[], "1");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    // Polls without changes re-check nothing.
    std::thread::sleep(Duration::from_millis(600));
    p.write("a.py", "async def handler():\n    return 1\n");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "the last report is clean");
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with("a.py:5:5: EFF101 (async-blocking-call) [error] ")
            && stdout.contains("5 |     time.sleep(1)")
            && stdout.contains("\n  = help: use `await asyncio.sleep(...)`"),
        "full output with the source line:\n{stdout}"
    );
}

const JOBS: &str = "import time\n\n\nclass Worker:\n    def __init__(self):\n        self.count = 0\n\n    def tick(self):\n        self.count += 1\n\n\ndef bump(w: Worker):\n    w.tick()\n\n\nasync def _job():\n    time.sleep(1)\n\n\ndef helper():\n    return 1\n\n\ndef drive():\n    _job().send(None)\n    helper()\n    helper()\n";

#[test]
fn watch_rechecks_a_coroutine_that_stops_being_sync_driven() {
    let p = Project::new("watch_sync_driven");
    p.write("pkg/__init__.py", "")
        .write("pkg/jobs.py", JOBS)
        .write("pkg/entry.py", "def other():\n    return 1\n");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    // `_job` is only driven by hand (`.send(None)`): relaxed.
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    // An `await _job()` elsewhere makes it an event-loop coroutine: `jobs.py` is re-checked.
    p.write(
        "pkg/entry.py",
        "from pkg.jobs import _job\n\n\nasync def entry():\n    await _job()\n",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    p.write("pkg/entry.py", "def other():\n    return 1\n");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout
            .contains("pkg/jobs.py:17:5: EFF101 [error] `_job` runs the waiting call `time.sleep`"),
        "{stdout}"
    );
}

/// Replace a file's content atomically, keeping its modification time (as file synchronization
/// tools do).
fn replace_keeping_mtime(path: &std::path::Path, content: &[u8]) {
    let stamp = std::fs::metadata(path).unwrap().modified().unwrap();
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, content).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&tmp)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

#[test]
fn watch_notices_replacements_that_keep_the_modification_time() {
    let p = Project::new("watch_unreadable");
    let caller = "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/util.py", "def helper():\n    return 1\n")
        .write("pkg/api.py", caller)
        .write("pkg/api2.py", caller)
        .write("pkg/broken.py", "def f(:\n");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "4");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 5 file(s)");
    // The file with the syntax error is a module heki knows nothing about; deleting it changes
    // nothing else.
    std::fs::remove_file(p.dir.join("pkg/broken.py")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 4 file(s)");
    // The helper is replaced by a blocking one with the old modification time.
    replace_keeping_mtime(
        &p.dir.join("pkg/util.py"),
        b"import time\n\n\ndef helper():\n    time.sleep(1)\n",
    );
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 4 file(s)");
    // So are the callers: one is no longer UTF-8, the other no longer parses. Both are
    // reported, as `heki check` reports them. One replacement per re-check: two quick
    // replacements may land in one re-check or in two.
    replace_keeping_mtime(&p.dir.join("pkg/api.py"), b"\xff\xfe");
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 4 file(s)");
    replace_keeping_mtime(&p.dir.join("pkg/api2.py"), b"def handler(:\n");
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 4 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains(
            "pkg/api.py:1:1: invalid-syntax [error] the file is not text in its encoding: stream did not contain valid UTF-8"
        ) && stdout.contains("pkg/api2.py:1:13: invalid-syntax [error] syntax error"),
        "{stdout}"
    );
}

#[test]
fn watch_follows_stubs_deleted_callees_and_files_that_stop_being_utf8() {
    let p = Project::new("watch_stub_delete");
    let calls_helper =
        |def: &str| format!("from pkg.util import helper\n\n\n{def}\n    helper()\n");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n",
        )
        .write("pkg/api.py", &calls_helper("async def handler():"))
        // `pkg.jobs.job` is defined by the module and by its stub, which wins (the module's
        // names resolve through the stub's declarations, hence its import).
        .write("pkg/jobs.py", &calls_helper("def job():"))
        .write(
            "pkg/jobs.pyi",
            "from pkg.util import helper\n\n\ndef job() -> None: ...\n",
        );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "5");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 5 file(s)");
    // Editing the sibling stub does not mask `pkg/jobs.py`.
    p.write("pkg/jobs.pyi", "from pkg.util import helper\n\nx: int\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 5 file(s)");
    // An edit of `helper` keeps `handler` reported.
    p.write(
        "pkg/util.py",
        "import time\n\n\ndef helper():\n    time.sleep(2)\n",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 5 file(s)");
    // Removing a sibling `.pyi` stub keeps the `.py` module's declarations alive.
    std::fs::remove_file(p.dir.join("pkg/jobs.pyi")).unwrap();
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 4 file(s)");
    // Deleting the callee re-checks its callers: `handler` no longer blocks.
    std::fs::remove_file(p.dir.join("pkg/util.py")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    // A changed file that is no longer UTF-8 is a report of its own.
    std::fs::write(p.dir.join("pkg/api.py"), b"\xff\xfe").unwrap();
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(out.stdout)
            .unwrap()
            .matches(" EFF101 ")
            .count(),
        4,
        "reported by the first check and the three re-checks before the deletion"
    );
}

#[test]
fn watch_fails_like_check_on_invalid_rule_options() {
    let p = Project::new("watch_check_errors");
    p.write("pkg/__init__.py", "")
        .write("pkg/util.py", "def helper():\n    return 1\n")
        // A configuration error only the rules see: `heki check` fails before reporting.
        .write(
            "heki.toml",
            "[[write-owners]]\nname = \"store\"\ntargets = [\"fields\"]\n",
        );
    let out = common::heki_command()
        .args(["check", "--heuristic", "--watch"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("error: heki.toml:3:12: invalid write-owners target `fields`"),
        "{stderr}"
    );
    assert_eq!(p.check(&[]).0, 2);
}

const RULE_OPTION_TABLES: &str = "class LocalParser:\n    config = 1\n    results: list[int] = []\n\n\ndef gate(name, check):\n    return check\n\n\nGATES = (gate(\"a\", lambda self: bool(self.results)),)\n";

/// A setting can name what an edit removes from the project: the class pattern of a
/// `lambda-parameters` table whose only class is renamed. The watch then prints what `heki check`
/// prints, the error alone, and ends with its exit code, until an edit makes the checks pass
/// again.
#[test]
fn watch_reports_a_check_failing_on_a_rule_option_until_it_passes() {
    let p = Project::new("watch_rule_option_failure");
    let renamed = RULE_OPTION_TABLES.replace("LocalParser", "OtherParser");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"gate\"\nscopes = [{ passed-to = \"pkg.tables.gate\", parameter = \"check\" }]\nforbid-reads = [\"pkg.tables.LocalParser.*\"]\nallow-reads = [\"pkg.tables.LocalParser.config\"]\n\n[[tool.heki.lambda-parameters]]\npassed-to = \"pkg.tables.gate\"\nparameter = \"check\"\nclasses = [\"pkg.tables.Local*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/tables.py", &renamed);
    let concise = ["--output-format", "concise"];
    let (code, out, check) = p.check(&concise);
    assert_eq!((code, out.as_str()), (2, ""), "{check}");
    let failed =
        format!("{check}[heki watch] 0 diagnostic(s) in 0 file(s); watching for changes.\n");
    let first = common::heki_command()
        .args(["check", "--heuristic", "--fail-on", "warning", "--watch"])
        .args(concise)
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    assert_eq!(first.status.code(), Some(2));
    assert_eq!(String::from_utf8(first.stdout).unwrap(), "");
    assert_eq!(String::from_utf8(first.stderr).unwrap(), failed);
    p.write("pkg/tables.py", RULE_OPTION_TABLES);
    let (child, rx) = spawn_watch(&p, &concise, "2");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    p.write("pkg/tables.py", &renamed);
    let lines = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 0 file(s)");
    assert_eq!(lines, failed.lines().collect::<Vec<_>>());
    p.write("pkg/tables.py", RULE_OPTION_TABLES);
    let lines = wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    assert_eq!(lines.len(), 1, "{lines:#?}");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.matches(" EFF201 ").count(), 2, "{stdout}");
}

#[test]
fn watch_validates_severities_and_loads_the_summary_snapshot() {
    let p = Project::new("watch_snapshot");
    p.enable_mut103()
        .write("pkg/__init__.py", "")
        .write("pkg/api.py", "def add(items):\n    return items\n");
    assert!(
        common::heki_command()
            .args(["snapshot", "--write"])
            .current_dir(&p.dir)
            .status()
            .unwrap()
            .success()
    );
    p.write(
        "pkg/api.py",
        "def add(items):\n    items.append(1)\n    return items\n",
    );
    let (child, rx) = spawn_watch(
        &p,
        &["--extend-select", "MUT103", "--output-format", "concise"],
        "0",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("pkg/api.py:1:1: MUT103 [warning, heuristic] `add` gained side effects"),
    );
    // An unknown `lint.severity` key is a configuration error before watching starts.
    p.write("heki.toml", "[lint.severity]\nNOPE1 = \"warning\"\n");
    let out = common::heki_command()
        .args(["check", "--heuristic", "--watch"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("error: heki.toml:2:1: unknown rule selector `NOPE1` in `lint.severity`")
    );
}

#[test]
fn watch_reports_what_check_reports() {
    // A call chain through three files: the positions of the hops in the files a re-check does
    // not cover come from their text, as in `heki check`.
    let p = Project::new("watch_like_check");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/low.py",
            "import requests\n\n\ndef fetch(url):\n    return requests.get(url)\n",
        )
        .write(
            "pkg/mid.py",
            "from pkg.low import fetch\n\n\ndef helper(url):\n    return fetch(url)\n",
        )
        .write(
            "pkg/top.py",
            "from pkg.mid import helper\n\n\nasync def handler(url):\n    return helper(url)\n",
        );
    let (code, check, _) = p.check(&["--output-format", "json"]);
    assert_eq!(code, 1);
    let watch = common::heki_command()
        .args(["check", "--heuristic", "--watch", "--output-format", "json"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    let json = |text: &[u8]| -> serde_json::Value { serde_json::from_slice(text).unwrap() };
    assert_eq!(json(&watch.stdout), json(check.as_bytes()));
}

/// A failing circular import of the default rules comes and goes with the edits of the other
/// module of the cycle.
#[test]
fn watch_rechecks_the_module_a_circular_import_fails_in() {
    let p = Project::new("watch_circular_import");
    let failing = "from pkg.b import helper_b\n\n\ndef helper_a():\n    return 1\n";
    p.write("pyproject.toml", "[project]\nname = \"pkg\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/a.py", failing)
        .write(
            "pkg/b.py",
            "def helper_b():\n    return 2\n\n\nfrom pkg.a import helper_a\n",
        );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    p.write(
        "pkg/a.py",
        "def helper_a():\n    return 1\n\n\nfrom pkg.b import helper_b\n",
    );
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    p.write("pkg/a.py", failing);
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout.matches("pkg/b.py:5:19: IMP102 [error] ").count(),
        2,
        "{stdout}"
    );
}

/// `--output-format json` writes the result of each check on a line of its own, an empty one too.
#[test]
fn watch_writes_one_line_of_json_per_check() {
    let p = Project::new("watch_json_lines");
    let source = |body: &str| format!("import time\n\n\nasync def go():\n    {body}\n");
    p.write("app.py", &source("time.sleep(1)"));
    let mut child = common::heki_command()
        .args(["check", "--watch", "--output-format", "json"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "2")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            tx.send(line).unwrap();
        }
    });
    // Where each report of the next line starts and ends.
    let next = || -> Vec<[u64; 4]> {
        let line = wait_for(&rx, "").concat();
        let diags: Vec<serde_json::Value> = serde_json::from_str(&line).unwrap();
        (diags.iter())
            .map(|d| ["line", "column", "end_line", "end_column"].map(|k| d[k].as_u64().unwrap()))
            .collect()
    };
    assert_eq!(next(), [[5, 5, 5, 18]]);
    p.write("app.py", &source("time.sleep(\n        1)"));
    assert_eq!(next(), [[5, 5, 6, 11]]);
    p.write("app.py", &source("pass"));
    assert_eq!(next(), Vec::<[u64; 4]>::new());
    assert!(common::wait_or_hang(&mut child, "the watch").success());
    assert_eq!(rx.recv().ok(), None);
}

/// The line of a check a setting fails has the notice, as the output of `heki check` has.
#[test]
fn watch_writes_the_notice_that_fails_a_check_into_its_line() {
    let p = Project::new("watch_json_notice");
    p.write("app.py", "def go() -> None: ...\n").write(
        "heki.toml",
        "[lint]\nignore = [\"MUT204\"]\nunchecked-contracts = \"error\"\n\n[[call-owners]]\nname = \"go\"\ntargets = [\"app.go\"]\nallowed-callers = []\n",
    );
    let (code, check, _) = p.heki(&["check", "--output-format", "json"]);
    let out = common::heki_command()
        .args(["check", "--watch", "--output-format", "json"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    assert_eq!((code, out.status.code()), (1, Some(1)));
    let line: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(line[0]["rule_code"], "unchecked-contracts");
    let check: serde_json::Value = serde_json::from_str(&check).unwrap();
    assert_eq!(line, check);
}

/// What a check leaves unchecked fails the watch as it fails `heki check`, with the same records:
/// the imported files left out, and the importers whose walks stop at their budget.
#[test]
fn watch_fails_for_what_the_check_leaves_unchecked() {
    let p = Project::new("watch_unchecked");
    let config = |level: &str| {
        format!(
            "[lint]\nunchecked-contracts = \"{level}\"\n\n[[import-boundaries]]\nname = \"no-json\"\nimporters = [\"c.*\"]\nforbid-imports = [\"json\"]\nreach = \"all\"\nfail = false\n"
        )
    };
    p.write("c/__init__.py", "")
        .write("c/m399.py", "import json\n");
    for i in 0..399 {
        p.write(&format!("c/m{i}.py"), &format!("import c.m{}\n", i + 1));
    }
    let both = |level: &str, count: usize| {
        p.write("heki.toml", &config(level));
        let (code, check, _) = p.heki(&["check", "--output-format", "json"]);
        let out = common::heki_command()
            .args(["check", "--watch", "--output-format", "json"])
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{level}: {check}");
        let watch: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
        let check: Vec<serde_json::Value> = serde_json::from_str(&check).unwrap();
        assert_eq!(watch, check, "{level}");
        let unchecked = check
            .iter()
            .filter(|r| r["rule_code"] == "unchecked-contracts");
        let found = (code, unchecked.count());
        assert_eq!(found, (i32::from(count > 0), count), "{level}");
        String::from_utf8(out.stderr).unwrap()
    };
    both("error", 1);
    p.write("generated.py", "")
        .write(".hekiignore", "generated.py\n")
        .write("app.py", "import generated\n");
    both("error", 2);
    let err = both("warning", 0);
    assert_eq!(err.matches("warning: ").count(), 2, "{err}");
}

/// A file change is judged as a check judges it: the import of a file left out fails the results
/// from then on, and a warning is said once until the configuration is loaded again.
#[test]
fn watch_says_what_is_left_unchecked_after_each_change() {
    for (level, first, later, code) in [("error", 1, 1, 1), ("warning", 1, 0, 0)] {
        let p = Project::new(&format!("watch_unchecked_change_{level}"));
        p.write("generated.py", "")
            .write(".hekiignore", "generated.py\n")
            .write("app.py", "def go() -> None: ...\n")
            .write(
                "heki.toml",
                &format!("[lint]\nunchecked-contracts = \"{level}\"\n\n[[call-owners]]\nname = \"go\"\ntargets = [\"app.go\"]\nallowed-callers = []\n"),
            );
        let said = |lines: &[String]| {
            let start = format!("{level}: the analyzed files import 1 project file(s)");
            lines.iter().filter(|l| l.starts_with(&start)).count()
        };
        let (child, rx) = spawn_watch(&p, &[], "2");
        let done = "[heki watch] 0 diagnostic(s)";
        assert_eq!(said(&wait_for(&rx, done)), 0);
        p.write("app.py", "import generated\n\n\ndef go() -> None: ...\n");
        assert_eq!(said(&wait_for(&rx, done)), first, "{level}");
        p.write("app.py", "import generated\n\n\ndef go() -> int: ...\n");
        assert_eq!(said(&wait_for(&rx, done)), later, "{level}");
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{level}");
    }
}

/// A walk of an import contract judges the module of a file left out that was created since, once
/// an analyzed file changes.
#[test]
fn watch_judges_the_import_of_a_file_left_out_since() {
    let p = Project::new("watch_left_out_import");
    p.write("pkg/__init__.py", "")
        .write(".hekiignore", "sub.py\n")
        .write("app.py", "from pkg import sub\n")
        .write("other.py", "")
        .write(
            "heki.toml",
            "[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.sub\", \"app\"]\nreach = \"all\"\n",
        );
    let (child, rx) = spawn_watch(&p, &[], "1");
    wait_for(&rx, "[heki watch] 0 diagnostic(s)");
    p.write("pkg/sub.py", "");
    p.write("other.py", "x = 1\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s)");
    assert_eq!(child.wait_with_output().unwrap().status.code(), Some(1));
}

/// An error that keeps the watch from starting is one line too, with the object `heki check`
/// writes for it.
#[test]
fn a_watch_that_cannot_start_writes_its_error_on_one_line_of_json() {
    let p = Project::new("watch_json_error");
    p.write("app.py", "x = 1\n")
        .write("heki.toml", "[lint\nselect = []\n");
    let args = ["check", "--output-format", "json"];
    let run = |more: &[&str]| {
        let mut heki = common::heki_command();
        common::output(heki.args(args).args(more).current_dir(&p.dir))
    };
    let (code, watched, _) = run(&["--watch"]);
    assert_eq!((code, watched.lines().count()), (2, 1), "{watched}");
    let (code, check, _) = run(&[]);
    assert_eq!(code, 2, "{check}");
    assert!(check.starts_with("{\n  \"error\": {\n"), "{check}");
    let parsed = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    assert_eq!(parsed(&watched)["error"]["path"], "heki.toml");
    assert_eq!(parsed(&watched), parsed(&check));
}

/// `--watch` writes the GitHub annotations `heki check` writes, each at the final severity of its
/// report: a heuristic report of an `error` rule is a warning, at any `fail-on`, unless
/// `lint.fail` names its rule.
#[test]
fn watch_writes_the_annotation_levels_check_writes() {
    let p = Project::new("watch_github_levels");
    p.write("app/__init__.py", "")
        .write(
            "app/maybe.py",
            "import time\n\n\ndef pause(seconds: float) -> None:\n    if seconds > 0:\n        time.sleep(seconds)\n\n\nasync def handler(seconds: float) -> None:\n    pause(seconds)\n",
        )
        .write(
            "app/jobs.py",
            "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
        );
    for (config, fail_on, maybe) in [
        ("", "error", "::warning "),
        ("", "warning", "::warning "),
        ("[lint]\nfail = [\"EFF101\"]\n", "error", "::error "),
    ] {
        p.write("heki.toml", config);
        let args = [
            "--heuristic",
            "--output-format",
            "github",
            "--fail-on",
            fail_on,
        ];
        let (_, check, _) = p.heki(&[&["check"][..], &args].concat());
        assert!(check.starts_with("::error file=app/jobs.py,"), "{check}");
        assert!(
            check.contains(&format!("\n{maybe}file=app/maybe.py,")),
            "{fail_on}: {check}"
        );
        let watch = common::heki_command()
            .args(["check", "--watch"])
            .args(args)
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        assert_eq!(String::from_utf8(watch.stdout).unwrap(), check, "{fail_on}");
    }
}

/// `--watch` colors its reports as `heki check` colors them.
#[test]
fn watch_colors_its_reports_like_check() {
    let p = Project::new("watch_color");
    p.write(
        "app.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    let stdout = |watch: &[&str]| {
        let out = common::heki_command()
            .args(["check", "--heuristic", "--color", "always"])
            .args(watch)
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let watched = stdout(&["--watch"]);
    assert!(
        watched.contains("\x1b[1m\x1b[31mEFF101\x1b[0m"),
        "{watched:?}"
    );
    assert_eq!(watched, stdout(&[]));
}

const LEVELS: &str = "LEVELS = [\"low\", \"mid\", \"high\"]\n";
const LEVELS_GROWN: &str =
    "LEVELS = [\"low\", \"mid\", \"high\"]\n\n\ndef add(level):\n    LEVELS.append(level)\n";
const LEVELS_USER: &str = "from pkg.levels import LEVELS\n\n\ndef ranks(xs):\n    out = []\n    for x in xs:\n        out.append(LEVELS.index(x))\n    return out\n";

#[test]
fn watch_rechecks_the_user_of_a_small_display_in_another_file() {
    // `OPT112` skips scans of a small display; whether another module's list is one comes
    // from that module's declarations, so re-checking only the user (the watch re-checks the
    // files a change affects) reports what checking the whole project reports.
    let p = Project::new("watch_small_display");
    p.write("pkg/__init__.py", "")
        .write("pkg/levels.py", LEVELS)
        .write("pkg/user.py", LEVELS_USER);
    // `OPT112` is opt-in: name it.
    let (child, rx) = spawn_watch(
        &p,
        &["--extend-select", "OPT112", "--output-format", "concise"],
        "2",
    );
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    p.write("pkg/levels.py", LEVELS_GROWN);
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    let (code, check, _) = p.check(&["--extend-select", "OPT112", "--output-format", "concise"]);
    assert_eq!(code, 1, "{check}");
    assert!(check.starts_with("pkg/user.py:7:20: OPT112 "), "{check}");
    p.write("pkg/levels.py", LEVELS);
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        stdout, check,
        "the watch's re-check of the user equals `heki check`"
    );
}

/// The output of `heki check` without the headings it puts above the possible bugs and the
/// improvements: the watch prints the reports alone.
fn without_headings(check: &str) -> String {
    let mut text = check.to_owned();
    for heading in [
        "Possible bugs: heki has not shown that they hold",
        "Improvements: slower code that computes the right result",
    ] {
        text = text
            .replace(&format!("{heading}\n\n"), "")
            .replace(&format!("{heading}\n"), "");
    }
    text
}

const SORT_LOW: &str = "def sort_values(values):\n    values.sort()\n";
const SORT_MID: &str =
    "from pkg.low import sort_values\n\n\ndef relay(values):\n    sort_values(values)\n";
const SORT_STATS: &str = "from collections.abc import Sequence\n\nfrom pkg.mid import relay\n\n\ndef median(values: Sequence[float]) -> float:\n    relay(values)\n    return values[len(values) // 2]\n";

#[test]
fn watch_rechecks_a_call_chain_whose_end_moves() {
    // `MUT110`'s call chain ends at the first function whose own body changes the parameter:
    // when the middle helper starts changing it too, its summary stays the same, but the chain
    // of the report two files up loses its last hop.
    let p = Project::new("watch_chain_end");
    p.write("pkg/__init__.py", "")
        .write("pkg/low.py", SORT_LOW)
        .write("pkg/mid.py", SORT_MID)
        .write("pkg/stats.py", SORT_STATS);
    let (child, rx) = spawn_watch(&p, &[], "1");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 4 file(s)");
    p.write("pkg/mid.py", &format!("{SORT_MID}    values[0] = 0\n"));
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 4 file(s)");
    let (code, check, _) = p.check(&[]);
    assert_eq!(code, 1, "{check}");
    let check = without_headings(&check);
    // The helpers type nothing, so the report names no line (it is heuristic): its chain is
    // the call into `relay` alone.
    assert_eq!(
        check.matches("  = related: ").count(),
        1,
        "the chain ends in `relay`:\n{check}"
    );
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.contains("  = related: pkg/mid.py:5:5: `relay` calls `pkg.low.sort_values`"),
        "the first report goes down to `sort_values`:\n{stdout}"
    );
    assert!(
        stdout.ends_with(&check),
        "the watch's re-check equals `heki check`:\n{stdout}"
    );
}

#[test]
fn watch_reloads_when_src_becomes_a_package() {
    let p = Project::new("watch_src_layout");
    p.write(
        "src/pkg/util.py",
        "import time\n\n\ndef wait():\n    time.sleep(1)\n",
    )
    .write(
        "caller.py",
        "from pkg.util import wait\n\n\nasync def call():\n    wait()\n",
    );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    // `src/` is a source root: the helper is `pkg.util`.
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    // A package itself, `src/` names its modules `src.*`: the import no longer reaches the helper.
    p.write("src/__init__.py", "");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("caller.py:5:5: EFF101 "),
    );
}

#[test]
fn watch_reloads_when_a_directory_testpaths_name_comes() {
    let p = Project::new("watch_testpaths");
    p.write(
        "pytest.ini",
        "[pytest]\npython_files = check_*.py\ntestpaths = suite\n",
    )
    .write(
        "shop/check_io.py",
        "import time\n\n\nasync def poll():\n    time.sleep(1)\n",
    );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    // Without `suite/`, pytest looks for its files in the whole project.
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    std::fs::create_dir(p.dir.join("suite")).unwrap();
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn watch_compares_with_the_ratchet_baseline_like_check() {
    let p = Project::new("watch_baseline");
    let blocking = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    p.write("a.py", blocking);
    assert_eq!(p.check(&["--baseline", "b.toml", "--update-baseline"]).0, 0);
    let (child, rx) = spawn_watch(
        &p,
        &["--baseline", "b.toml", "--output-format", "concise"],
        "2",
    );
    let lines = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    assert!(!lines.iter().any(|l| l.contains("ignored")), "{lines:#?}");
    // A second call grows the entry: both calls are reported, as by `heki check`.
    p.write("a.py", &format!("{blocking}    time.sleep(2)\n"));
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 1 file(s)");
    // Allowing both in the baseline file reloads the workspace.
    p.write("b.toml", &p.read("b.toml").replace(" }", ", count = 2 }"));
    assert_eq!(p.check(&["--baseline", "b.toml"]).0, 0);
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
}

/// The exit status and stdout of a watch that ends on its own, failing the test (and killing the
/// watch) once it runs past [`common::HANG`].
fn finish(mut child: std::process::Child) -> (std::process::ExitStatus, String) {
    let status = common::wait_or_hang(&mut child, "the watch");
    let mut stdout = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take().unwrap(), &mut stdout).unwrap();
    (status, stdout)
}

/// The stale entries of the baseline decide the result of a report as they decide `heki check`.
#[test]
fn watch_judges_stale_baseline_entries_like_check() {
    let p = Project::new("watch_baseline_exact");
    let blocking = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    p.write("a.py", &format!("{blocking}    time.sleep(2)\n"));
    assert_eq!(p.check(&["--baseline", "b.toml", "--update-baseline"]).0, 0);
    p.write("a.py", blocking).write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nbaseline-exact = true\n",
    );
    let concise = ["--baseline", "b.toml", "--output-format", "concise"];
    let notice = "can shrink 2 -> 1";
    let (code, out, err) = p.check(&concise);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(
        format!("{out}{err}").matches(notice).count(),
        1,
        "{out}{err}"
    );
    let (child, rx) = spawn_watch(&p, &concise, "1");
    let first = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)").join("\n");
    // The second call makes the entry exact again.
    p.write("a.py", &format!("{blocking}    time.sleep(2)\n"));
    let second = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)").join("\n");
    let (status, stdout) = finish(child);
    let all = format!("{stdout}{first}");
    assert_eq!(all.matches(notice).count(), 1, "{all}");
    assert!(!second.contains(notice), "{second}");
    assert_eq!(status.code(), Some(0));
    // An entry that matches no report fails with `lint.report-unused-suppressions` too.
    p.write("a.py", "x = 1\n").write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nreport-unused-suppressions = true\n",
    );
    let unused = "matched no report (`--update-baseline` removes it)";
    let (code, out, err) = p.check(&concise);
    assert_eq!(code, 1, "{out}{err}");
    assert!(format!("{out}{err}").contains(unused), "{out}{err}");
    let (child, rx) = spawn_watch(&p, &concise, "0");
    let first = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)").join("\n");
    let (status, stdout) = finish(child);
    let all = format!("{stdout}{first}");
    assert!(all.contains(unused), "{all}");
    assert_eq!(status.code(), Some(1));
}

/// A baseline entry that holds only reports of a contract with `baseline = "never"` fails the
/// watch as it fails `heki check`.
#[test]
fn watch_refuses_an_entry_of_a_never_contract_like_check() {
    let p = Project::new("watch_baseline_never");
    let config = |never: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"MUT201\"]\n\n[[tool.heki.write-owners]]\n\
             name = \"guard\"\ntargets = [\"pkg.model.Model.alpha\"]\n\
             allowed-writers = [\"pkg.store\"]\n{never}"
        )
    };
    p.write("pyproject.toml", &config(""))
        .write("pkg/__init__.py", "")
        .write(
            "pkg/model.py",
            "class Model:\n    def __init__(self) -> None:\n        self.alpha = 1\n",
        )
        .write(
            "pkg/views.py",
            "from pkg.model import Model\n\n\ndef touch(m: Model) -> None:\n    m.alpha = 5\n",
        );
    assert_eq!(p.check(&["--update-baseline"]).0, 0);
    p.write("pyproject.toml", &config("baseline = \"never\"\n"));
    let refused = "holds only reports of contracts with `baseline = \"never\"`";
    let (code, out, err) = p.check(&[]);
    assert!(format!("{out}{err}").contains(refused), "{out}{err}");
    assert_ne!(code, 0);
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "0");
    let first = wait_for(&rx, "[heki watch]").join("\n");
    let (status, stdout) = finish(child);
    let all = format!("{stdout}{first}");
    assert!(all.contains(refused), "{all}");
    assert_eq!(status.code(), Some(code));
}

#[test]
fn watch_resumes_when_the_baseline_the_configuration_names_is_created() {
    let p = Project::new("watch_missing_baseline");
    let blocking = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    p.write("a.py", blocking).write("heki.toml", "");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    // The configuration now names a baseline that does not exist: nothing is checked.
    p.write("heki.toml", "baseline = \"b.toml\"\n");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 0 file(s)");
    // Creating it resumes the reports without touching `heki.toml`.
    p.write(
        "b.toml",
        "version = 2\n\n[[entries]]\npath = \"a.py\"\nqualname = \"other\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// While `IMP302` runs, the `uv.lock` it reads reloads the workspace when it appears and changes.
#[test]
fn watch_follows_the_lock_of_the_project() {
    let p = Project::new("watch_lock");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"acme\"\ndependencies = [\"httpx\"]\n\n[project.optional-dependencies]\nredis = [\"redis\"]\n",
    )
    .write("acme/__init__.py", "import redis\n");
    let lock = |required: &str| {
        format!(
            "version = 1\n\n[[package]]\nname = \"acme\"\nsource = {{ virtual = \".\" }}\n\
             dependencies = [{{ name = \"httpx\" }}]\n\n[package.metadata]\n\
             requires-dist = [{{ name = \"httpx\" }}]\n\n[[package]]\nname = \"httpx\"\n\
             dependencies = [{required}]\n\n[[package]]\nname = \"redis\"\n"
        )
    };
    let args = ["--select", "IMP302", "--output-format", "concise"];
    let (child, rx) = spawn_watch(&p, &args, "2");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    p.write("uv.lock", &lock("{ name = \"redis\" }"));
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    p.write("uv.lock", &lock(""));
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// A file that cannot be read fails the run, unlike one that does not parse, which is a report.
#[cfg(unix)]
#[test]
fn watch_fails_on_a_file_that_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new("watch_unreadable_file");
    p.write("a.py", "x = 1\n").write("b.py", "y = 2\n");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    let (tmp, b) = (p.dir.join("b.tmp"), p.dir.join("b.py"));
    std::fs::write(&tmp, "y = 3\n").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A process that reads every file anyway (root) cannot see the failure.
    let readable = std::fs::read(&tmp).is_ok();
    std::fs::rename(&tmp, &b).unwrap();
    let files = if readable { 2 } else { 1 };
    let lines = wait_for(
        &rx,
        &format!("[heki watch] 0 diagnostic(s) in {files} file(s)"),
    );
    let out = child.wait_with_output().unwrap();
    std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o644)).unwrap();
    if !readable {
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("error: b.py: cannot read the file: ")),
            "{lines:#?}"
        );
        assert_eq!(out.status.code(), Some(2));
    }
}

/// A file that could not be read and then reads, but is not text in its encoding, is a report of
/// its own: the earlier failure to read it is over and no longer fails the run.
#[cfg(unix)]
#[test]
fn watch_drops_a_read_failure_once_the_file_reads_as_a_report() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new("watch_unreadable_then_undecodable");
    p.write("a.py", "x = 1\n").write("b.py", "y = 2\n");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    let (tmp, b) = (p.dir.join("b.tmp"), p.dir.join("b.py"));
    std::fs::write(&tmp, "y = 3\n").unwrap();
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o000)).unwrap();
    // A process that reads every file anyway (root) cannot see the failure.
    let readable = std::fs::read(&tmp).is_ok();
    std::fs::rename(&tmp, &b).unwrap();
    let files = if readable { 2 } else { 1 };
    wait_for(
        &rx,
        &format!("[heki watch] 0 diagnostic(s) in {files} file(s)"),
    );
    let undecodable = p.dir.join("b.tmp2");
    std::fs::write(&undecodable, b"y = '\xff'\n").unwrap();
    std::fs::rename(&undecodable, &b).unwrap();
    let lines = wait_for(&rx, "[heki watch] 1 diagnostic(s)");
    let out = child.wait_with_output().unwrap();
    assert!(
        !lines.iter().any(|l| l.contains("cannot read the file")),
        "{lines:#?}"
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("invalid-syntax"), "{stdout}");
    assert_eq!(out.status.code(), Some(1));
}

/// A Ratchet baseline holds the report of a file that does not parse, as for `heki check`: a
/// file that breaks later is a new report.
#[test]
fn watch_compares_the_reports_of_files_that_do_not_parse_with_the_baseline() {
    let p = Project::new("watch_baseline_syntax");
    p.write("a.py", "x = 1\n").write("broken.py", "def f(:\n");
    assert_eq!(p.check(&["--baseline", "b.toml", "--update-baseline"]).0, 0);
    let (child, rx) = spawn_watch(
        &p,
        &["--baseline", "b.toml", "--output-format", "concise"],
        "1",
    );
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    p.write("a.py", "def g(:\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(
        stdout.starts_with("a.py:1:7: invalid-syntax [error] "),
        "{stdout}"
    );
}

/// The note on the heuristic reports a watch withholds counts them as `--heuristic` prints them,
/// across the files: the call sites of one root cause past the folding threshold are one report.
#[test]
fn watch_counts_withheld_reports_as_they_fold() {
    let p = Project::new("watch_withheld_folded");
    let calls = "    maybe_wait(flag)\n".repeat(6);
    p.write("app/__init__.py", "")
        .write(
            "app/net.py",
            "import time\n\n\ndef wait(seconds: float) -> None:\n    time.sleep(seconds)\n\n\ndef maybe_wait(flag: bool) -> None:\n    if flag:\n        wait(1.0)\n",
        )
        .write(
            "app/a.py",
            &format!("from app.net import maybe_wait\n\n\nasync def h(flag: bool) -> None:\n{calls}"),
        )
        .write(
            "app/b.py",
            &format!("from app.net import maybe_wait\n\n\nasync def k(flag: bool) -> None:\n{calls}"),
        )
        // A heuristic `MUT114` report, which no output folds (the change is of an object below the
        // cached one): the counts of the files add up by rule.
        .write(
            "app/c.py",
            "from functools import cache\n\n\n@cache\ndef table():\n    return {\"a\": []}\n\n\ndef fill(x):\n    table()[\"a\"].append(x)\n",
        );
    let out = common::heki_command()
        .args(["check", "--watch", "--output-format", "concise"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(
        stderr.contains("Not shown: 2 heuristic report(s), which may be wrong"),
        "{stderr}"
    );
    // So does one of a project with a heki configuration, unless that sets `lint.heuristic`.
    let table = "[project]\nname = \"t\"\n\n[tool.heki]\ntarget-version = \"py312\"\n";
    let off = format!("{table}\n[tool.heki.lint]\nheuristic = false\n");
    for (config, told) in [(table, true), (&off, false)] {
        p.write("pyproject.toml", config);
        let out = common::heki_command()
            .args(["check", "--watch", "--output-format", "concise"])
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert!(
            stderr.contains("[heki watch] 0 diagnostic(s)")
                && stderr.contains("Not shown: 2 heuristic report(s)") == told,
            "{config}: {stderr}"
        );
    }
    // They fold after the waiting call moved and then one of the files calling it.
    p.write("pyproject.toml", table);
    let (child, rx) = spawn_watch_with(&p, &["--output-format", "concise"], "2");
    let counted = "Not shown: 2 heuristic report(s)";
    for moved in ["app/net.py", "app/a.py"] {
        let seen = wait_for(&rx, "Not shown:");
        assert!(seen.last().unwrap().starts_with(counted), "{seen:#?}");
        p.write(moved, &format!("# a note\n{}", p.read(moved)));
    }
    let seen = wait_for(&rx, "Not shown:");
    assert!(seen.last().unwrap().starts_with(counted), "{seen:#?}");
    assert_eq!(finish(child).0.code(), Some(0));
}

#[test]
fn watch_keeps_reporting_unchanged_files_that_do_not_parse() {
    let p = Project::new("watch_persistent_errors");
    p.write("pkg/__init__.py", "")
        .write("pkg/bad.py", "def f(:\n")
        .write(
            "pkg/util.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n",
        )
        .write(
            "pkg/api.py",
            "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n",
        );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 4 file(s)");
    // Another file changes: the syntax error of the unchanged one is still there.
    p.write(
        "pkg/api.py",
        "from pkg.util import helper\n\n\nasync def handler():\n    helper()\n    helper()\n",
    );
    wait_for(&rx, "[heki watch] 3 diagnostic(s) in 4 file(s)");
    // The helper is no longer UTF-8: like `heki check`, the project goes on with a module it
    // knows nothing about in its place, and the caller no longer reaches the blocking call.
    std::fs::write(p.dir.join("pkg/util.py"), b"\xff\xfe").unwrap();
    wait_for(&rx, "[heki watch] 2 diagnostic(s) in 4 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    let last = String::from_utf8(out.stdout).unwrap();
    let check = p.check(&["--output-format", "concise"]).1;
    assert_eq!(check.lines().count(), 2, "{check}");
    assert!(last.ends_with(&check), "{last}\n{check}");
}

#[test]
fn watch_rechecks_a_caller_saved_in_the_same_poll_as_its_callee() {
    let p = Project::new("watch_one_poll");
    let caller = "from z import wait\n\n\nasync def handler():\n    wait()\n";
    p.write("a.py", caller)
        .write("z.py", "def wait():\n    return 1\n");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    // Both saved between two polls: `a.py` is analyzed first, against the old `wait`.
    p.write("a.py", &format!("# edited\n{caller}"))
        .write("z.py", "import time\n\n\ndef wait():\n    time.sleep(1)\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn watch_survives_a_deleted_input_and_a_broken_configuration() {
    let p = Project::new("watch_recovers");
    let blocking = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";
    p.write("app/api.py", blocking);
    let (child, rx) = spawn_watch(&p, &["app", "--output-format", "concise"], "4");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    // The watched directory is gone for a while (a checkout), then back.
    std::fs::remove_dir_all(p.dir.join("app")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 0 file(s)");
    p.write("app/api.py", blocking);
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    // The configuration is malformed for a while: reported once, then fixed.
    p.write("pyproject.toml", "[project\n");
    let lines = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 0 file(s)");
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("error: ") && l.contains("TOML")),
        "{lines:#?}"
    );
    // Polls that find the broken configuration unchanged report nothing.
    assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn watch_reads_changed_files_in_their_declared_encoding() {
    let p = Project::new("watch_latin1");
    let legacy = |body: &[u8]| {
        [
            b"# -*- coding: iso-8859-1 -*-\n# caf\xe9\n".as_slice(),
            body,
        ]
        .concat()
    };
    std::fs::write(
        p.dir.join("legacy.py"),
        legacy(b"async def handler():\n    pass\n"),
    )
    .unwrap();
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    std::fs::write(
        p.dir.join("legacy.py"),
        legacy(b"import time\n\n\nasync def handler():\n    time.sleep(1)  # \xe9\n"),
    )
    .unwrap();
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains("legacy.py:7:5: EFF101 ")
    );
}

#[test]
fn watch_drops_a_package_moved_away_with_its_modules() {
    let p = Project::new("watch_package_moved");
    p.write("main.py", "x = 1\n")
        .write("pkg/__init__.py", "")
        .write(
            "pkg/core.py",
            "import time\n\n\ndef helper():\n    time.sleep(1)\n",
        )
        .write(
            "pkg/users.py",
            "from pkg.core import helper\n\n\nasync def handler():\n    helper()\n",
        );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "1");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 4 file(s)");
    // One rename takes the callee and its caller out of the project at once (a hidden
    // directory is not discovered).
    std::fs::rename(p.dir.join("pkg"), p.dir.join(".pkg_old")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0));
}

// Unix only: the directory is made unreadable with permission bits; on Windows that takes an
// access control list, which std cannot set.
#[cfg(unix)]
#[test]
fn watch_reports_a_directory_it_cannot_list_until_it_can() {
    use std::os::unix::fs::PermissionsExt;
    let p = Project::new("watch_unlistable");
    p.write(
        "a.py",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    )
    .write("sub/b.py", "x = 1\n");
    let locked = p.dir.join("sub");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&locked).is_ok(); // running as root
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        return;
    }
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let lines = wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    // Reported once while the directory stays unlistable; the last results are kept.
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("error: failed to walk `.`") && l.contains("Permission denied")),
        "{lines:#?}"
    );
    assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    let lines = wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    assert!(
        !lines.iter().any(|l| l.starts_with("error: ")),
        "{lines:#?}"
    );
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

#[test]
fn watch_keeps_a_package_whose_directory_holds_data_files() {
    let p = Project::new("watch_data_directory");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[tool.heki.lint]\nextend-select = [\"IMP107\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/data/__init__.py", "")
    .write("pkg/data/words.csv", "")
    .write("pkg/empty/__init__.py", "");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 3 file(s)");
    std::fs::remove_file(p.dir.join("pkg/data/__init__.py")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    std::fs::remove_file(p.dir.join("pkg/empty/__init__.py")).unwrap();
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 1 file(s)");
    let out = child.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("`pkg.empty`"));
}

#[test]
fn watch_notices_an_included_file_created_after_the_include_failed_the_load() {
    let p = Project::new("watch_include_recovers");
    let text = "class Model:\n    def __init__(self) -> None:\n        self.fields: list[int] = []\n\n\ndef bad_write(m: Model) -> None:\n    m.fields = [2]\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", text)
        .write("heki.toml", "");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    // The include names a file that does not exist yet: the load fails.
    p.write("heki.toml", "include = [\"contracts/w.toml\"]\n");
    let lines = wait_for(&rx, "[heki watch] 0 diagnostic(s) in 0 file(s)");
    assert!(lines.iter().any(|l| l.starts_with("error: ")), "{lines:#?}");
    // Creating it is noticed, though the main file did not change again.
    p.write(
        "contracts/w.toml",
        "[[write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Model.fields\"]\nallowed-writers = [\"pkg.m.ok_write\"]\n",
    );
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(1));
}

/// A contract's `unresolved = "report"` through a rule that is ignored is warned about as
/// `heki check` warns: on start, and once on each configuration reload, not on a file change.
#[test]
fn watch_warns_about_an_unresolved_setting_whose_rule_is_ignored() {
    let p = Project::new("watch_unresolved_unselected");
    let toml = |name: &str, ignore: &str| {
        format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [{ignore}]\n\n\
             [[tool.heki.read-owners]]\nname = \"{name}\"\ntargets = [\"pkg.m.Parser.results\"]\n\
             allowed-readers = [\"pkg.m.Parser\"]\nunresolved = \"report\"\n"
        )
    };
    let warning = |name: &str| {
        format!(
            "warning: `lint.ignore` turns off `MUT206`, so `unresolved = \"report\"` of the \
             read-owners contract `{name}` reports nothing: take `MUT206` out of `lint.ignore`, \
             or set `unresolved = \"ignore\"`"
        )
    };
    p.write("pkg/__init__.py", "")
        .write("pkg/m.py", "class Parser:\n    results: list[int] = []\n")
        .write("pyproject.toml", &toml("r", "\"MUT206\""));
    let (child, rx) = spawn_watch(&p, &[], "2");
    let lines = wait_for(&rx, " diagnostic(s) in 2 file(s)");
    assert_eq!(
        lines.iter().filter(|l| **l == warning("r")).count(),
        1,
        "{lines:#?}"
    );
    // A file change checks again without loading the configuration.
    p.write(
        "pkg/m.py",
        "class Parser:\n    results: list[int] = []\n\n\ndef f():\n    return 1\n",
    );
    let lines = wait_for(&rx, " diagnostic(s) in 2 file(s)");
    assert!(
        !lines.iter().any(|l| l.starts_with("warning:")),
        "{lines:#?}"
    );
    // A reload warns once more, for the contract as it is now.
    p.write("pyproject.toml", &toml("second", "\"MUT206\""));
    let lines = wait_for(&rx, " diagnostic(s) in 2 file(s)");
    assert_eq!(
        lines.iter().filter(|l| **l == warning("second")).count(),
        1,
        "{lines:#?}"
    );
    assert!(!lines.contains(&warning("r")), "{lines:#?}");
    child.wait_with_output().unwrap();
}

/// A file of a new domain makes a contract of the table with `{domain}`: the project is loaded
/// again before its reports are shown, and again when the domain goes.
#[test]
fn watch_reloads_when_a_name_of_a_contract_gets_or_loses_a_value() {
    let p = Project::new("watch_names");
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{domain}.model.State.*\"]\nallowed-writers = [\"org.{domain}.store.*\"]\n",
    )
    .write("org/d00/model.py", "class State:\n    value = 0\n")
    .write(
        "user.py",
        "from org.d01.model import State\n\n\ndef put(state: State) -> None:\n    state.value = 1\n",
    );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    p.write("org/d01/model.py", "class State:\n    value = 0\n");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 3 file(s)");
    std::fs::remove_file(p.dir.join("org/d01/model.py")).unwrap();
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    let (status, _) = finish(child);
    assert_eq!(status.code(), Some(0));
}

/// A file that imports the module an entry of `producers` starts with, by name in a function, makes it
/// one outside the project: the project is loaded again, and again when the import goes.
#[test]
fn watch_reloads_when_a_file_imports_the_module_of_a_producer() {
    let p = Project::new("watch_modules_outside");
    let get = "def get():\n    return __import__(\"mail\")\n";
    p.write(
        "heki.toml",
        "[[readonly-returns]]\nname = \"mail\"\nproducers = [\"mail.*\"]\n",
    )
    .write("web.py", get)
    .write(
        "shop.py",
        "class Plan:\n    def mail(self) -> dict[str, int]:\n        return {\"a\": 1}\n\n\ndef f(plan: Plan) -> None:\n    got = plan.mail()\n    got[\"b\"] = 2\n",
    );
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "2");
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    p.write("web.py", "");
    wait_for(&rx, "[heki watch] 1 diagnostic(s) in 2 file(s)");
    p.write("web.py", get);
    wait_for(&rx, "[heki watch] 0 diagnostic(s) in 2 file(s)");
    let (status, _) = finish(child);
    assert_eq!(status.code(), Some(0));
}

/// More values than a table may have, or more `invalidation` contracts than there may be, are an
/// error, on start and after a change, that ends when one of them goes.
#[test]
fn watch_checks_again_when_a_name_has_fewer_values_than_the_limit() {
    let state = "[[write-owners]]\nname = \"state\"\ntargets = [\"org.{module}.State.*\"]\nallowed-writers = [\"org.{module}\"]\n";
    names_over_a_limit(
        "watch_names_limit",
        state,
        256,
        "`{module}` of write-owners `state` stands for 257 values",
    );
    let index = "[[invalidation]]\nname = \"index\"\ntargets = [\"org.{module}.State.*\"]\ninvalidators = [\"org.{module}.refresh\"]\n";
    names_over_a_limit(
        "watch_names_invalidations",
        index,
        64,
        "65 `invalidation` contracts, with one for each value of `{module}`; at most 64 are supported",
    );
}

/// `heki watch` with the contract `config`, of whose name one more module than the `limit` there
/// is, then as many as that, one more, and as many again: the `error`, and one report.
fn names_over_a_limit(name: &str, config: &str, limit: usize, error: &str) {
    let p = Project::new(name);
    p.write("heki.toml", config)
        .write(
            "org/m0.py",
            "from org.m1 import State\n\n\ndef put(state: State) -> None:\n    state.value = 1\n",
        )
        .write("org/m1.py", "class State:\n    value = 0\n");
    for i in 2..=limit {
        p.write(&format!("org/m{i}.py"), "");
    }
    let last = format!("org/m{limit}.py");
    let checked = format!("[heki watch] 1 diagnostic(s) in {limit} file(s)");
    let (child, rx) = spawn_watch(&p, &["--output-format", "concise"], "3");
    let exceeded = |lines: &[String]| {
        assert!(lines.iter().any(|l| l.contains(error)), "{lines:#?}");
    };
    exceeded(&wait_for(&rx, "[heki watch] 0 diagnostic(s) in "));
    std::fs::remove_file(p.dir.join(&last)).unwrap();
    wait_for(&rx, &checked);
    p.write(&last, "");
    exceeded(&wait_for(&rx, "[heki watch] 0 diagnostic(s) in "));
    std::fs::remove_file(p.dir.join(&last)).unwrap();
    wait_for(&rx, &checked);
    let (status, _) = finish(child);
    assert_eq!(status.code(), Some(1));
}
