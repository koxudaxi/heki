//! `heki check --since` with a cache: where the reports of the base come from (`HEKI_CACHE_TRACE`),
//! after each kind of change between two runs. Every run must print what a run with no cache
//! prints.

mod common;

use common::Project;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A class whose attribute a contract gives one writer, and a function writing it all the same.
const STORE: &str = "\
class Store:
    def __init__(self) -> None:
        self.extras: list[int] = []


def fill(store: Store) -> None:
    store.extras = [1]
";

const CONTRACT: &str = "\
[[write-owners]]
name = \"extras\"
targets = [\"**.Store.extras\"]
allowed-writers = [\"owner\"]
";

/// A handler that blocks, by a helper of another module.
const HANDLER: &str = "\
from pkg.waits import wait


async def old_handler() -> None:
    wait()
";

const WAITS: &str = "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n";

/// What a run printed, with its exit code.
type Printed = (i32, String, String);

struct Repo {
    p: Project,
}

impl Repo {
    /// A repository whose one commit has a report of a contract and one of a rule.
    fn new(name: &str) -> Self {
        let r = Self {
            p: Project::new(&format!("since_cache_{name}")),
        };
        r.git(&["init", "-q", "-b", "main"]);
        (r.p)
            .write(".gitignore", ".heki_cache/\n.venv/\n")
            .write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write("heki.toml", CONTRACT)
            .write("pkg/__init__.py", "")
            .write("pkg/store.py", STORE)
            .write("pkg/waits.py", WAITS)
            .write("pkg/handler.py", HANDLER)
            .write("pkg/plain.py", "def one() -> int:\n    return 1\n");
        r.commit();
        r
    }

    fn git(&self, args: &[&str]) {
        let settings = [
            "user.name=Test",
            "user.email=test@example.com",
            "commit.gpgsign=false",
        ];
        let settings = settings.iter().flat_map(|setting| ["-c", setting]);
        let out = (Command::new("git").args(settings).args(args))
            .current_dir(&self.p.dir)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?} failed: {err}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "a commit"]);
    }

    fn write(&self, rel: &str, text: &str) -> &Self {
        self.p.write(rel, text);
        self
    }

    fn check(&self, args: &[&str], cached: bool) -> Printed {
        let mut command = common::heki_command();
        for var in ["VIRTUAL_ENV", "CONDA_PREFIX", "CONDA_DEFAULT_ENV"] {
            command.env_remove(var);
        }
        if cached {
            (command.env_remove("HEKI_NO_CACHE")).env("HEKI_CACHE_TRACE", "1");
        }
        let args = ["check", "--output-format", "concise"].iter().chain(args);
        common::output(command.args(args).current_dir(&self.p.dir))
    }

    /// What `heki check --since HEAD <args>` prints, and where the reports of the run and those
    /// of the base came from.
    fn since(&self, args: &[&str]) -> (Printed, Vec<String>) {
        self.since_ref("HEAD", args)
    }

    fn since_ref(&self, git_ref: &str, args: &[&str]) -> (Printed, Vec<String>) {
        let args = [&["--since", git_ref], args].concat();
        let (code, out, err) = self.check(&args, true);
        let (ways, err): (Vec<&str>, Vec<&str>) =
            (err.split_inclusive('\n')).partition(|line| line.starts_with("heki cache: "));
        let ways: Vec<String> = (ways.iter())
            .map(|way| way.trim_start_matches("heki cache: ").trim_end().to_owned())
            .collect();
        let printed = (code, out, err.concat());
        assert_eq!(printed, self.check(&args, false), "{ways:?}");
        (printed, ways)
    }

    /// The packs of the cache: the ones with an analysis, and the ones without.
    fn packs(&self) -> [Vec<PathBuf>; 2] {
        let versions = std::fs::read_dir(self.p.dir.join(".heki_cache")).unwrap();
        let folders = versions.map(|entry| entry.unwrap().path());
        let folder = folders.into_iter().find(|path| path.is_dir()).unwrap();
        let files = std::fs::read_dir(folder).unwrap();
        let packs = files.map(|entry| entry.unwrap().path());
        let packs = packs.filter(|path| path.extension().is_some_and(|ext| ext == "pack"));
        let (without, with) = packs.partition(|pack| {
            let bytes = std::fs::read(pack).unwrap();
            String::from_utf8_lossy(&bytes).contains("\"state\":null")
        });
        [with, without]
    }
}

/// A new handler that blocks, beside what `pkg/plain.py` had.
fn plain_with_a_handler(name: &str) -> String {
    format!(
        "from pkg.waits import wait\n\n\ndef one() -> int:\n    return 1\n\n\nasync def {name}() -> None:\n    wait()\n"
    )
}

fn is_warm(way: &str) -> bool {
    way.starts_with("base warm (")
}

/// The base is analyzed from the analysis the run just kept, and once: the next runs, with other
/// edits too, take its reports from the cache, and start from their own analysis.
#[test]
fn a_base_is_analyzed_once_from_the_analysis_of_the_run() {
    let r = Repo::new("once");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let ((code, out, err), ways) = r.since(&[]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(out.contains("pkg/plain.py:9:5: EFF101"), "{out}");
    assert!(
        !out.contains("pkg/handler.py") && !out.contains("pkg/store.py"),
        "{out}"
    );
    assert!(
        err.contains("2 report(s) were there at `HEAD`"),
        "{out}{err}"
    );
    assert_eq!(ways[0], "cold (no run with these settings)");
    assert!(is_warm(&ways[1]) && ways.len() == 2, "{ways:?}");

    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["hit", "base hit"]);

    r.write("pkg/plain.py", &plain_with_a_handler("newer_handler"));
    let (_, ways) = r.since(&[]);
    assert!(ways[0].starts_with("warm ("), "{ways:?}");
    assert_eq!(ways[1..], ["base hit"]);

    // The next base is another state of the same files.
    r.commit();
    r.write("pkg/handler.py", "def quiet() -> None:\n    pass\n")
        .write("pkg/plain.py", &plain_with_a_handler("last_handler"));
    let (_, ways) = r.since(&[]);
    assert!(
        ways[0].starts_with("warm (") && is_warm(&ways[1]),
        "{ways:?}"
    );
    let (_, ways) = r.since_ref("HEAD~1", &[]);
    assert!(ways[0] == "hit" && is_warm(&ways[1]), "{ways:?}");

    // One pack for the runs and one for the bases, which goes first when the cache is full.
    let [runs, bases] = r.packs();
    let used = |pack: &Path| std::fs::metadata(pack).unwrap().modified().unwrap();
    assert_eq!((runs.len(), bases.len()), (1, 1));
    assert!(used(&runs[0]) >= used(&bases[0]));
}

/// A run without a cache, and the previews and passes of fixes, analyze the base as it is.
#[test]
fn runs_that_make_fixes_or_keep_no_cache_take_no_base_from_it() {
    let r = Repo::new("without");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    r.since(&[]);
    for args in [&["--no-cache"][..], &["--diff"], &["--fix"]] {
        let (_, ways) = r.since(args);
        assert!(!ways.iter().any(|way| way.starts_with("base")), "{ways:?}");
    }
}

/// A module renamed after the base was kept keeps its old reports: they follow the names its
/// modules have now, in the place of a report and in what it names.
#[test]
fn a_renamed_module_keeps_the_reports_of_a_kept_base() {
    let r = Repo::new("renamed");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let (_, ways) = r.since(&[]);
    assert!(is_warm(&ways[1]), "{ways:?}");

    r.git(&["mv", "pkg/store.py", "pkg/shop.py"]);
    let ((_, out, err), ways) = r.since(&[]);
    assert_eq!(ways[1], "base hit", "{ways:?}");
    assert!(!out.contains("MUT201"), "{out}");
    assert!(err.contains("2 report(s) were there"), "{err}");

    // From an analysis that has the new name.
    r.commit();
    r.write("pkg/plain.py", &plain_with_a_handler("last_handler"));
    let (_, ways) = r.since(&[]);
    assert!(is_warm(&ways[1]), "{ways:?}");
    let ((_, out, err), ways) = r.since_ref("HEAD~1", &[]);
    assert!(is_warm(&ways[1]), "{ways:?}");
    assert!(!out.contains("MUT201"), "{out}");
    assert!(err.contains("2 report(s) were there"), "{err}");
}

/// A file the change deletes is there in the base, with the reports it had a part in.
#[test]
fn a_deleted_file_is_analyzed_again_in_the_base() {
    let r = Repo::new("deleted");
    std::fs::remove_file(r.p.dir.join("pkg/waits.py")).unwrap();
    r.write(
        "pkg/handler.py",
        "import time\n\n\ndef wait() -> None:\n    time.sleep(1)\n\n\nasync def old_handler() -> None:\n    wait()\n",
    );
    let (_, ways) = r.since(&[]);
    assert!(is_warm(&ways[1]), "{ways:?}");
    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["hit", "base hit"]);

    // A file that does not parse in the base is one of its reports.
    r.write("pkg/broken.py", "def (:\n");
    r.commit();
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    for base in ["base warm (", "base hit"] {
        let ((_, out, _), ways) = r.since(&[]);
        assert!(ways[1].starts_with(base), "{ways:?}");
        assert!(!out.contains("invalid-syntax"), "{out}");
    }
}

/// Where a link took the place of a file, the path of the base leads to another file on the disk.
/// Such a base is neither kept nor taken from the cache.
#[cfg(unix)]
#[test]
fn a_file_replaced_by_a_link_analyzes_the_base_by_itself() {
    let r = Repo::new("link");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"))
        .write(".shared/waits.py", WAITS)
        .write(".shared/broken.py", "def (:\n");
    r.since(&[]);
    let path = r.p.dir.join("pkg/waits.py");
    let cold = "base cold (a path of the base leads to another file now)";
    for target in ["../.shared/waits.py", "../.shared/broken.py"] {
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(target, &path).unwrap();
        for _ in 0..2 {
            let (_, ways) = r.since(&[]);
            assert_eq!(ways[1], cold, "{target}");
        }
    }
    std::fs::remove_file(&path).unwrap();
    r.write("pkg/waits.py", WAITS);
    let (_, ways) = r.since(&[]);
    assert_eq!(ways[1], "base hit");
}

/// The base has the contracts of its commit: a change of one makes the settings of its analysis
/// others, so it is analyzed by itself, and once, whatever the contracts of the run become.
#[test]
fn a_changed_contract_analyzes_the_base_by_itself() {
    let r = Repo::new("contract");
    let tightened = CONTRACT.replace("\"owner\"", "\"pkg.store.fill\"");
    r.write("heki.toml", &tightened)
        .write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let (_, ways) = r.since(&[]);
    assert_eq!(ways[1], "base cold (the base has other settings)");
    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["hit", "base hit"]);

    r.write("heki.toml", &tightened.replace("fill", "refill"));
    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["cold (no run with these settings)", "base hit"]);

    // The same contract on other lines names other places.
    let r = Repo::new("contract_lines");
    r.write("heki.toml", &format!("# Who writes what.\n{CONTRACT}"))
        .write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let ((_, out, _), ways) = r.since(&[]);
    assert_eq!(ways[1], "base cold (the base has other settings)");
    assert!(!out.contains("MUT201"), "{out}");
}

/// Runs that read the settings of the base, or fail on a change of them, take the same base.
#[test]
fn runs_that_compare_the_settings_share_the_kept_base() {
    let r = Repo::new("locked");
    let tightened = CONTRACT.replace("\"owner\"", "\"pkg.store.fill\"");
    r.write("heki.toml", &tightened)
        .write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let (_, ways) = r.since(&["--locked-config"]);
    assert!(ways[0].starts_with("cold") && is_warm(&ways[1]), "{ways:?}");
    let (_, ways) = r.since(&["--locked-config"]);
    assert_eq!(ways, ["hit", "base hit"]);
    let ((code, _, err), ways) = r.since(&["--deny-wall-changes"]);
    assert_eq!((code, &*ways[1]), (1, "base hit"), "{err}");
}

/// The other settings of the base are those of the run: a change of one asks for both again, and
/// the base starts from the analysis with the new setting.
#[test]
fn a_changed_setting_analyzes_the_base_from_the_new_analysis() {
    let r = Repo::new("setting");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    r.since(&[]);
    r.write(
        "heki.toml",
        &format!("[lint]\nignore = [\"EFF101\"]\n\n{CONTRACT}"),
    );
    r.git(&["add", "heki.toml"]);
    r.git(&["commit", "-q", "-m", "a setting", "heki.toml"]);
    let ((code, out, err), ways) = r.since(&[]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(ways[0], "cold (no run with these settings)");
    assert!(is_warm(&ways[1]), "{ways:?}");

    // The command line gives settings too.
    let (_, ways) = r.since(&["--select", "MUT"]);
    assert_eq!(ways[0], "cold (no run with these settings)");
    assert!(is_warm(&ways[1]), "{ways:?}");
}

/// A base whose analysis read a package of the Python environment is kept while the package is.
#[test]
fn a_changed_library_environment_analyzes_the_base_again() {
    const SITE: &str = ".venv/lib/python3.12/site-packages";
    const CONNECTS: &str = "import sqlite3\n\ndef connect() -> sqlite3.Connection: ...\n";
    let r = Repo::new("environment");
    r.write(
        "heki.toml",
        &format!("[library-types]\ndiscover-python = true\n\n{CONTRACT}"),
    )
    .write(
        ".venv/pyvenv.cfg",
        "home = /nonexistent/bin\nversion_info = 3.12.4\n",
    )
    .write(&format!("{SITE}/envlib/__init__.pyi"), CONNECTS)
    .write(
        "pkg/rows.py",
        "import envlib\n\n\nasync def rows() -> None:\n    envlib.connect().execute(\"select 1\")\n",
    );
    r.commit();
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let ((_, _, err), _) = r.since(&["--heuristic"]);
    assert!(err.contains("3 report(s) were there"), "{err}");
    let (_, ways) = r.since(&["--heuristic"]);
    assert_eq!(ways, ["hit", "base hit"]);

    r.write(
        &format!("{SITE}/envlib/__init__.pyi"),
        "def connect() -> int: ...\n",
    );
    let ((_, _, err), ways) = r.since(&["--heuristic"]);
    assert_eq!(ways[0], "cold (the Python environment changed)");
    assert!(is_warm(&ways[1]), "{ways:?}");
    assert!(err.contains("2 report(s) were there"), "{err}");
}

/// The reports of the base are taken before any baseline, so another one leaves them.
#[test]
fn a_changed_baseline_leaves_the_kept_base() {
    let r = Repo::new("baseline");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    let baseline = ["--baseline", "recorded.toml"];
    let update = [&["check", "--update-baseline"], &baseline[..]].concat();
    let record = || {
        let mut heki = common::heki_command();
        let printed = common::output(heki.args(&update).current_dir(&r.p.dir));
        assert_eq!(printed.0, 0, "{printed:?}");
    };
    record();
    let ((code, out, err), ways) = r.since(&baseline);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(ways, ["cold (no run with these settings)"], "{err}");

    r.write("pkg/handler.py", &format!("{HANDLER}    wait()\n"));
    let ((code, out, err), ways) = r.since(&baseline);
    assert_eq!(code, 1, "{out}{err}");
    assert!(is_warm(&ways[1]), "{ways:?}");
    r.write("pkg/handler.py", HANDLER);
    r.write("pkg/plain.py", &plain_with_a_handler("last_handler"));
    std::fs::remove_file(r.p.dir.join("recorded.toml")).unwrap();
    record();
    r.write("pkg/handler.py", &format!("{HANDLER}    wait()\n"));
    let (_, ways) = r.since(&baseline);
    assert_eq!(ways, ["cold (no run with these settings)", "base hit"]);
}

/// A damaged file of the kept base reads as missing: the base is analyzed again and kept.
#[test]
fn a_damaged_base_is_analyzed_again() {
    let r = Repo::new("damaged");
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    r.since(&[]);
    let [_, bases] = r.packs();
    let pack = std::fs::read(&bases[0]).unwrap();
    let text = String::from_utf8_lossy(&pack).into_owned();
    let (_, entries) = text.split_once("\"entries\":[\"").unwrap();
    let entry = &entries[..entries.find('"').unwrap()];
    let entry = (bases[0].parent().unwrap().join("entries"))
        .join(&entry[..2])
        .join(entry);
    for file in [&bases[0], &entry] {
        let mut bytes = std::fs::read(file).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(file, bytes).unwrap();
        let (_, ways) = r.since(&[]);
        assert!(ways[0] == "hit" && is_warm(&ways[1]), "{ways:?}");
        let (_, ways) = r.since(&[]);
        assert_eq!(ways, ["hit", "base hit"]);
    }
}

/// A run over a part of the project, which reads more of the imports, analyzes the same part of
/// the base and keeps it beside that of the whole.
#[test]
fn a_run_that_leaves_files_out_keeps_a_base_of_its_own() {
    let r = Repo::new("part");
    r.write(
        "tools/run.py",
        "from pkg.plain import one\n\n\ndef run() -> int:\n    return one()\n",
    );
    r.commit();
    r.write("pkg/plain.py", &plain_with_a_handler("new_handler"));
    r.since(&["."]);
    let ((code, out, err), ways) = r.since(&["pkg"]);
    assert_eq!(code, 1, "{out}{err}");
    assert!(is_warm(&ways[1]), "{ways:?}");
    for part in ["pkg", "."] {
        let (_, ways) = r.since(&[part]);
        assert_eq!(ways, ["hit", "base hit"]);
    }
}

/// Two files of one module, whose equal functions have one key: the reports of a contract in them
/// do not move with an edit of one, in the run or in its base.
#[test]
fn two_files_of_one_module_are_judged_again_in_the_run_and_the_base() {
    let r = Repo::new("one_module");
    r.write("pkg/store/__init__.py", STORE);
    r.commit();
    let with_lines = |lines: &str| STORE.replace("    store.", &format!("{lines}    store."));
    r.write("pkg/store.py", &with_lines("    print(1)\n"));
    let ((_, out, err), ways) = r.since(&[]);
    assert!(is_warm(&ways[1]), "{ways:?}");
    assert!(out.contains("pkg/store.py:8:5: MUT201"), "{out}{err}");
    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["hit", "base hit"]);

    r.write("pkg/store.py", &with_lines("    print(1)\n    print(2)\n"));
    let ((_, out, _), ways) = r.since(&[]);
    assert!(ways[0].starts_with("warm ("), "{ways:?}");
    assert!(out.contains("pkg/store.py:9:5: MUT201"), "{out}");
}

/// A module that the run leaves out and that came since the ref is none of the base, though the
/// analysis of the base starts from that of the run.
#[test]
fn a_module_left_out_since_the_base_is_none_of_its_modules() {
    let r = Repo::new("left_out");
    r.write(
        "heki.toml",
        "[lint]\nunmatched-contract-entries = \"ignore\"\n\n[[import-boundaries]]\nname = \"w\"\nlayers = [\"*.api\", \"pkg.plain\"]\n",
    )
    .write(".hekiignore", "api.py\n")
    .write("pkg/plain.py", "from pkg import api\n");
    r.commit();
    r.write("pkg/api.py", "");
    let ((code, out, err), ways) = r.since(&[]);
    assert!(is_warm(&ways[1]), "{ways:?}");
    assert!(code == 1 && out.contains("imports `pkg.api`"), "{out}{err}");
    let (_, ways) = r.since(&[]);
    assert_eq!(ways, ["hit", "base hit"]);

    r.commit();
    let ((code, out, err), ways) = r.since(&[]);
    assert!(ways[0] == "hit" && ways.len() == 2, "{ways:?}");
    assert_eq!(code, 0, "{out}{err}");
    std::fs::remove_file(r.p.dir.join("pkg/api.py")).unwrap();
    let ((code, out, err), ways) = r.since(&[]);
    assert!(ways[0].starts_with("warm ("), "{ways:?}");
    assert_eq!(code, 0, "{out}{err}");
}
