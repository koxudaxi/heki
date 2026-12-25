//! Shared helpers for the end-to-end tests: a throwaway project directory, the real `heki`
//! binary, the time after which a test calls it hung, and an LSP client (`lsp`).

#![allow(dead_code)]

pub mod lsp;
pub mod panels;
pub mod paths;
pub mod schema;

pub use paths::repo_root;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// How long a test waits for `heki` (a run, a reply or report of the language server, a report
/// of `--watch`) before it fails as hung. It bounds a hang, never a cost: a debug build on a
/// loaded CI runner takes many times longer than on an idle machine, so a limit close to the
/// usual time fails correct runs. `e2e_analysis_bounds.rs` bounds the cost of a shape by its
/// growth from a smaller one instead.
pub const HANG: Duration = Duration::from_secs(300);

/// The `rule_code` of a record that `heki check --output-format json` adds for a setting that fails
/// the run.
const SETTINGS: [&str; 8] = [
    "baseline-exact",
    "baseline-not-updated",
    "baseline-reasons",
    "deny-wall-changes",
    "report-unused-suppressions",
    "unchecked-contracts",
    "unmatched-contract-entries",
    "unused-allowances",
];

/// The reports on code among the records of `heki check --output-format json`.
pub fn of_rules(mut records: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    records.retain(|r| !SETTINGS.contains(&r["rule_code"].as_str().unwrap()));
    records
}

/// The records of the rules `select` lists, among those of a run with `--select`: the rules of the
/// declared contracts run beside them.
pub fn of_selected(mut records: Vec<serde_json::Value>, select: &str) -> Vec<serde_json::Value> {
    records.retain(|r| select.split(',').any(|code| r["rule_code"] == code));
    records
}

/// How many times [`least_time`] runs a timed shape at most.
const TIMED_RUNS: usize = 3;

pub fn timed<T>(run: impl FnOnce() -> T) -> (T, Duration) {
    let started = Instant::now();
    let out = run();
    (out, started.elapsed())
}

/// The least time of three runs of `timed` (each gives its result and the time it took), and
/// their result, which every run must give. It times a cost that no step count meters yet
/// against a smaller or simpler shape: other work on the host makes a run slower, never faster,
/// so the least time is the closest to the work the run does.
pub fn least_time<T: PartialEq + std::fmt::Debug>(
    timed: impl Fn() -> (T, Duration),
) -> (T, Duration) {
    least_time_below(Duration::ZERO, timed)
}

/// [`least_time`], which runs `timed` again only while the least time so far is not below
/// `limit`: a bound that the least time is below `limit` holds from the first run below it.
pub fn least_time_below<T: PartialEq + std::fmt::Debug>(
    limit: Duration,
    timed: impl Fn() -> (T, Duration),
) -> (T, Duration) {
    let (first, mut least) = timed();
    for _ in 1..TIMED_RUNS {
        if least < limit {
            break;
        }
        let (again, took) = timed();
        assert_eq!(again, first, "a timed run gave another result");
        least = least.min(took);
    }
    (first, least)
}

/// The opt-in rules with a size-dependent rewrite, which `--fix` and `--diff` apply once a
/// selection names them.
pub const SIZE_DEPENDENT_RULES: &str = "OPT110,OPT111,OPT120,OPT121,OPT130";

/// The opt-in rules a run meant to take every analysis names: the heuristic rules `MUT118`,
/// `EFF117`, `EFF118` and `OPT112`, and the other opt-in `OPT` rules, whose Soundness-lane walks
/// the shapes bound too. An opt-in rule runs only when selected; `--heuristic` runs none of them.
pub const WALKING_OPT_IN_RULES: &str = "MUT118,EFF117,EFF118,OPT112,OPT103,OPT110,OPT111,OPT113,\
                                        OPT120,OPT121,OPT130";

/// Makes `dir` the top of a Git working tree, as `git init` leaves it: a `.git` directory with
/// `HEAD`, `objects`, and `refs`.
pub fn init_repository(dir: &Path) {
    for part in ["objects", "refs"] {
        std::fs::create_dir_all(dir.join(".git").join(part)).unwrap();
    }
    std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
}

/// The exit status of `child`, which is killed, failing the test, once it runs past [`HANG`].
pub fn wait_or_hang(child: &mut Child, what: &str) -> ExitStatus {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if started.elapsed() > HANG {
            let _ = child.kill();
            panic!("{what} ran past {HANG:?}: it hangs");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A new pipe at `path`.
pub fn fifo(path: &Path) -> PathBuf {
    let made = Command::new("mkfifo").arg(path).status();
    assert!(made.unwrap().success());
    path.to_path_buf()
}

/// `heki <args>` in `dir` with the cache on, while a thread writes `text` into the FIFO `fifo`
/// once. A run that opens the FIFO twice waits for a second writer, and fails as hung.
pub fn from_fifo(dir: &Path, args: &[&str], fifo: &Path, text: &str) -> (i32, String, String) {
    let writer = {
        let (fifo, text) = (fifo.to_path_buf(), text.to_owned());
        std::thread::spawn(move || std::fs::write(fifo, text))
    };
    let mut child = heki_command()
        .args(args)
        .current_dir(dir)
        .env_remove("HEKI_NO_CACHE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    wait_or_hang(&mut child, &format!("heki {args:?}"));
    let out = child.wait_with_output().unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    // A run that read to the end let the writer finish.
    let started = Instant::now();
    while !writer.is_finished() {
        assert!(
            started.elapsed() < HANG,
            "heki {args:?} left the FIFO unread: {stderr}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    writer.join().unwrap().unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    (out.status.code().unwrap(), stdout, stderr)
}

pub struct Project {
    pub dir: PathBuf,
}

/// Links to `packs` as they are now, for [`taken`]: a run that takes a pack marks it used, which
/// moves its time, so the time cannot tell a pack taken from one written anew.
pub fn keep(packs: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let dir = fresh_dir("kept");
    (packs.iter().enumerate())
        .map(|(i, pack)| {
            let link = dir.join(i.to_string());
            std::fs::hard_link(pack, &link).unwrap();
            (pack.clone(), link)
        })
        .collect()
}

/// Whether the pack [`keep`] linked is still the file it linked: the runs since took it, and
/// none wrote it anew. A time set through the link shows on the pack only when they are one file.
pub fn taken((pack, link): &(PathBuf, PathBuf)) -> bool {
    let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1 << 30);
    let file = std::fs::File::options().write(true).open(link).unwrap();
    file.set_modified(old).unwrap();
    std::fs::metadata(pack).unwrap().modified().unwrap() == old
}

/// A new empty directory under the temporary directory, named after `name`, that no other
/// directory of a running test shares. The process id keeps apart tests run as processes of
/// their own (nextest), and a count keeps apart the directories of one process: `cargo test` runs
/// the tests of a binary as threads of one process, and tests may share a name (a helper making
/// the same project for several tests). Each test file of a binary has this module, and so a
/// count, of its own: a number whose directory exists is taken, by another file's test or by an
/// earlier process that had the same id.
pub fn fresh_dir(name: &str) -> PathBuf {
    static MADE: AtomicUsize = AtomicUsize::new(0);
    loop {
        let n = MADE.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("heki_e2e_{name}_{}_{n}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) => assert_eq!(e.kind(), ErrorKind::AlreadyExists, "{}: {e}", dir.display()),
        }
    }
}

impl Project {
    pub fn new(name: &str) -> Self {
        let dir = fresh_dir(name);
        // Marks the project root.
        std::fs::write(dir.join("pyproject.toml"), "[project]\nname = \"t\"\n").unwrap();
        Self { dir }
    }

    /// Writes `rel` in one step: the text goes to a temporary file that is then renamed over
    /// `rel`, so a `--watch` poll never sees the truncated file of a plain write.
    pub fn write(&self, rel: &str, text: &str) -> &Self {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let tmp = p.with_file_name(format!(
            ".{}.heki-test-write",
            p.file_name().unwrap().to_string_lossy()
        ));
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, &p).unwrap();
        self
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    /// Enables `MUT103` in the project's `pyproject.toml`: `heki snapshot` writes the effect
    /// summaries for it.
    pub fn enable_mut103(&self) -> &Self {
        let config = self.read("pyproject.toml");
        let select = "extend-select = [\"MUT103\"]\n";
        let config = match config.split_once("[tool.heki.lint]\n") {
            Some((head, tail)) => format!("{head}[tool.heki.lint]\n{select}{tail}"),
            None => format!("{config}\n[tool.heki.lint]\n{select}"),
        };
        self.write("pyproject.toml", &config)
    }

    /// Run `heki <args>` in the project directory: `(exit code, stdout, stderr)`. A run that
    /// takes the cache ([`takes_the_cache`]) runs twice with a fresh cache folder, cold and
    /// then warm: the warm run must take the pack the cold run wrote, leave it as it is, and print
    /// the same bytes.
    pub fn heki(&self, args: &[&str]) -> (i32, String, String) {
        if !takes_the_cache(args) {
            return output(heki_command().args(args).current_dir(&self.dir));
        }
        let cache = fresh_dir("cache");
        let run = || {
            output(
                heki_command()
                    .args(args)
                    .current_dir(&self.dir)
                    .env_remove("HEKI_NO_CACHE")
                    .env("HEKI_CACHE_DIR", &cache),
            )
        };
        let cold = run();
        let written = keep(&packs(&cache));
        let warm = run();
        let shown = args.join(" ");
        assert_eq!(
            warm, cold,
            "`heki {shown}` printed another result warm than cold"
        );
        for kept in &written {
            assert!(
                taken(kept),
                "`heki {shown}` analyzed again instead of taking {:?}",
                kept.0
            );
        }
        let _ = std::fs::remove_dir_all(&cache);
        cold
    }

    /// `heki <args>` with the cache folder `cache`, which earlier runs of the project left, and
    /// the same run with no cache: their exit codes, stdout, and stderr must be equal, besides
    /// the line naming the way the cached run took (`HEKI_CACHE_TRACE`). The cached run analyzes
    /// again what changed however many files that reaches (`HEKI_CACHE_REFRESH_LIMIT`). The run
    /// with no cache's output, and that way (`hit`, `warm (...)`, or `cold (...)`).
    pub fn heki_incrementally(
        &self,
        cache: &Path,
        args: &[&str],
    ) -> ((i32, String, String), String) {
        let (code, out, err) = output(
            heki_command()
                .args(args)
                .current_dir(&self.dir)
                .env_remove("HEKI_NO_CACHE")
                .env("HEKI_CACHE_DIR", cache)
                .env("HEKI_CACHE_TRACE", "1")
                .env("HEKI_CACHE_REFRESH_LIMIT", "none"),
        );
        let (traced, err): (Vec<&str>, Vec<&str>) = err
            .split_inclusive('\n')
            .partition(|l| l.starts_with("heki cache: "));
        let way = (traced.concat().strip_prefix("heki cache: "))
            .unwrap_or_default()
            .trim_end()
            .to_owned();
        let cached = (code, out, err.concat());
        let cold = output(heki_command().args(args).current_dir(&self.dir));
        let shown = args.join(" ");
        assert_eq!(
            cached, cold,
            "`heki {shown}` with the cache ({way}) printed another result than with none"
        );
        (cold, way)
    }

    /// `heki check --heuristic --fail-on warning <args>`: the rules these tests exercise are
    /// heuristic, and without it they run only when named (`--no-heuristic` in `args` turns it
    /// off again); many of them report warnings, and with `--fail-on warning` exit code 1 says
    /// that a run reported something.
    pub fn check(&self, args: &[&str]) -> (i32, String, String) {
        let mut all = vec!["check", "--heuristic", "--fail-on", "warning"];
        all.extend_from_slice(args);
        self.heki(&all)
    }
}

/// Every report of [`Project::check`] with `args` in the JSON format, also those of the loops
/// output folds into one report with a count: each report shown for others is taken without its
/// count and suppressed in the file, until a run shows none. A line with two such reports of one
/// rule loses one, so the caller's expected list fails.
pub fn unfolded(p: &Project, args: &[&str]) -> Vec<serde_json::Value> {
    let run = [&["--output-format", "json"][..], args].concat();
    let mut every: Vec<serde_json::Value> = Vec::new();
    loop {
        let (code, stdout, stderr) = p.check(&run);
        assert!(code == 0 || code == 1, "exit {code}: {stdout}{stderr}");
        let mut shown: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        let mut folded = false;
        for d in &mut shown {
            let message = d["message"].as_str().unwrap().to_owned();
            let Some((own, _)) = message
                .split_once(" (+")
                .filter(|(_, count)| count.contains(" more calls in loops"))
            else {
                continue;
            };
            folded = true;
            d["message"] = own.into();
            every.push(d.clone());
            let (file, code) = (
                d["path"].as_str().unwrap(),
                d["rule_code"].as_str().unwrap(),
            );
            let at = usize::try_from(d["line"].as_u64().unwrap()).unwrap() - 1;
            let mut lines: Vec<String> = p.read(file).lines().map(str::to_owned).collect();
            lines[at].push_str(&format!("  # heki: ignore[{code}]"));
            p.write(file, &(lines.join("\n") + "\n"));
        }
        if !folded {
            every.extend(shown);
            every.sort_by_key(|d| {
                let at = |key: &str| d[key].as_u64().unwrap();
                let word = |key: &str| d[key].as_str().unwrap().to_owned();
                (word("path"), at("line"), at("column"), word("rule_code"))
            });
            return every;
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The worker threads of a `heki` a test starts: the tests run side by side, and a `--watch` run
/// re-analyzes files side by side like a server, so their threads together stay near the core
/// count. A test that needs another count sets `RAYON_NUM_THREADS` on the command afterwards.
const SPAWN_THREADS: (&str, &str) = ("RAYON_NUM_THREADS", "2");

/// `path` as heki's reports write it: with `/` separators on every platform.
/// The real `heki` binary, run as from a terminal wherever the tests run: without the variables
/// that choose `heki check`'s output format (`GITHUB_ACTIONS` is set in CI) and its colors, that
/// add lines to it, or that choose the way a cached run takes. It reads and writes no cache
/// (`HEKI_NO_CACHE`), unless a test turns it on.
pub fn heki_command() -> Command {
    let mut command = Command::new(heki_exe());
    command
        .env_remove("HEKI_TIMING")
        .env_remove("HEKI_CACHE_TRACE")
        .env_remove("HEKI_CACHE_REFRESH_LIMIT")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("GITHUB_WORKSPACE")
        .env_remove("HEKI_OUTPUT_FORMAT")
        .env_remove("HEKI_CACHE_DIR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env_remove("NO_COLOR")
        .env_remove("CLICOLOR")
        .env("HEKI_NO_CACHE", "true")
        .env(SPAWN_THREADS.0, SPAWN_THREADS.1);
    command
}

/// `text` without the escape codes that color it (`ESC [ ... m`).
pub fn uncolored(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('\x1b') {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find('m')
            .expect("an escape code ends with `m`");
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// The escape codes of the stylesheet's styles, as the colored outputs hold them.
pub mod esc {
    pub const RESET: &str = "\x1b[0m";
    pub const BOLD: &str = "\x1b[1m";
    pub const DIM: &str = "\x1b[2m";
    pub const RULE_CODE: &str = "\x1b[1m\x1b[31m";
    pub const ERROR: &str = "\x1b[1m\x1b[91m";
    pub const WARNING: &str = "\x1b[1m\x1b[33m";
    pub const COMMAND: &str = "\x1b[1m\x1b[96m";
    pub const PLACEHOLDER: &str = "\x1b[36m";
}

/// `(exit code, stdout, stderr)` of `command`.
pub fn output(command: &mut Command) -> (i32, String, String) {
    let out = command.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

/// Whether `heki <args>` reads and writes the cache and writes no other file: a `heki check`
/// without `--fix`, `--update-baseline`, `--report-suppressed`, `--walk-steps`, or `--watch`, or
/// a `heki recommend` that prints its report; neither with an option of the cache itself.
fn takes_the_cache(args: &[&str]) -> bool {
    const CACHE: &[&str] = &["--no-cache", "-n", "--cache-dir"];
    const NOT_CHECK: &[&str] = &[
        "--fix",
        "--diff",
        "--update-baseline",
        "--report-suppressed",
        "--walk-steps",
        "--watch",
        "--generate-prompt",
        "--output-format-json-schema",
    ];
    const NOT_RECOMMEND: &[&str] = &["--output-format-json-schema"];
    let others = match args.first() {
        Some(&"check") => NOT_CHECK,
        Some(&"recommend") => NOT_RECOMMEND,
        _ => return false,
    };
    let other = |arg: &str| {
        let name = arg.split_once('=').map_or(arg, |(name, _)| name);
        CACHE.contains(&name) || others.contains(&name)
    };
    !args.iter().any(|arg| other(arg))
}

/// The packs in the version folders of the cache folder `cache`.
pub fn packs(cache: &Path) -> Vec<PathBuf> {
    let entries = |dir: &Path| -> Vec<PathBuf> {
        (std::fs::read_dir(dir).into_iter().flatten().flatten())
            .map(|entry| entry.path())
            .collect()
    };
    (entries(cache).iter())
        .flat_map(|dir| entries(dir))
        .filter(|path| path.extension().is_some_and(|e| e == "pack"))
        .collect()
}

pub fn report_path(path: &Path) -> String {
    path.to_str()
        .unwrap()
        .replace(std::path::MAIN_SEPARATOR, "/")
}

/// The `heki` binary of the tests. nextest sets `NEXTEST_BIN_EXE_heki` when it runs a test (to
/// the binary of an archive where the archive is extracted); under plain `cargo test` the path
/// Cargo compiled in is the binary it just built (`paths`).
pub fn heki_exe() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_heki")
        .map_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_heki")), PathBuf::from)
}

pub fn repo_file(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap()
}

/// The first code block in `language` after `marker` in the documentation page `page`, without
/// the indentation of a tab and a first line that names the file.
pub fn page_block(page: &str, marker: &str, language: &str) -> String {
    let text = repo_file(page);
    let (_, after) = text.split_once(marker).unwrap();
    let mut lines = after.lines();
    let fence = lines
        .find(|line| line.trim_start() == format!("```{language}"))
        .unwrap();
    let indentation = &fence[..fence.len() - fence.trim_start().len()];
    lines
        .map(|line| line.strip_prefix(indentation).unwrap_or(line))
        .take_while(|line| *line != "```")
        .filter(|line| !line.starts_with("# .github/"))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// The CPython used by the differential tests (`HEKI_TEST_PYTHON`, default `python3.15`).
/// The tests fail rather than skip when it is missing: the M6 gate runs on real CPython.
pub fn python() -> String {
    std::env::var("HEKI_TEST_PYTHON").unwrap_or_else(|_| "python3.15".into())
}

/// Run a Python script in `dir` and return its stdout (panics on a non-zero exit).
pub fn run_python(dir: &Path, script: &str) -> String {
    let py = python();
    let out = Command::new(&py)
        .arg(script)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("cannot run `{py}` (set HEKI_TEST_PYTHON): {e}"));
    assert!(
        out.status.success(),
        "{py} {script} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// The code of the report `d` (`heki check --output-format json`) with its certainty where the
/// effect tests tell the tiers of one rule apart ([`with_tier`]).
pub fn tiered_code(d: &serde_json::Value) -> &str {
    with_tier(
        d["rule_code"].as_str().expect("a report has a code"),
        d["certainty"].as_str().expect("a report has a certainty"),
    )
}

/// `code` followed by ` [heuristic]`, as the concise output labels the report, for a heuristic
/// report of `EFF101` or `EFF103`, whose two tiers the effect tests tell apart; `code` alone
/// otherwise.
pub fn with_tier<'c>(code: &'c str, certainty: &str) -> &'c str {
    match (code, certainty) {
        ("EFF101", "heuristic") => "EFF101 [heuristic]",
        ("EFF103", "heuristic") => "EFF103 [heuristic]",
        _ => code,
    }
}

/// The code of a label [`with_tier`] writes: `EFF101` for `EFF101 [heuristic]`.
pub fn code_of(label: &str) -> &str {
    label.trim_end_matches(" [heuristic]")
}

/// `rules` with the label of the heuristic tier of `EFF101` and `EFF103` after each of them
/// ([`with_tier`]): the marks of a fixture name the tier its report must have
/// (`# EFF101 [heuristic]`).
pub fn with_tiers<'r>(rules: &[&'r str]) -> Vec<&'r str> {
    let mut out = Vec::new();
    for rule in rules {
        out.push(*rule);
        match *rule {
            "EFF101" => out.push("EFF101 [heuristic]"),
            "EFF103" => out.push("EFF103 [heuristic]"),
            _ => {}
        }
    }
    out
}

/// The `message` of a wall against blocking calls that `heki recommend` proposes.
pub const RECOMMEND_BLOCKING_MESSAGE: &str = "no function here reaches a blocking call: await an \
     async client or move the call out of these modules, or ask a maintainer to change this \
     contract";

/// The note on what the contract candidates are.
pub fn recommend_candidates_note() -> String {
    "the contract candidates are invariants the code keeps today, not architectural intent: \
     adopt only the boundaries you intend to keep. Each table sets a `message` that says what it \
     keeps and how to fix a crossing, which you may reword, and its reports fail `heki check`. \
     Consider a CODEOWNERS-protected heki.toml, and put the legacy violations of \
     a stricter wall in a Ratchet baseline, not in an allowed list."
        .to_owned()
}

/// Checks that the reports of `rules` on `files`, the modules of a package `app`, are the ones the
/// marks of their lines ask for: `# exact EFF101`, `# heuristic EFF101`.
pub fn check_tiers(name: &str, rules: &str, files: &[(&str, &str)]) {
    let p = Project::new(name);
    p.write("app/__init__.py", "");
    let mut asked = Vec::new();
    for (path, text) in files {
        p.write(path, text);
        for (i, line) in text.lines().enumerate() {
            if let Some((_, mark)) = line.split_once("  # ")
                && let Some((tier, code)) = mark.split_once(' ')
                && matches!(tier, "exact" | "heuristic")
            {
                asked.push((*path, i as u64 + 1, format!("{code} {tier}")));
            }
        }
    }
    // Before reports of one blocking call are folded into one.
    let (code, stdout, stderr) = p.heki(&["dump-open-premises", "--select", rules, "."]);
    assert_eq!(code, 0, "{stderr}");
    let out: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<(&str, u64, String)> = (out["reports"].as_array().unwrap().iter())
        .map(|r| {
            let text = |key: &str| r[key].as_str().unwrap();
            let tier = format!("{} {}", text("rule"), text("certainty"));
            (text("path"), r["line"].as_u64().unwrap(), tier)
        })
        .collect();
    found.sort_unstable();
    asked.sort_unstable();
    assert_eq!(found, asked, "{name}");
}
