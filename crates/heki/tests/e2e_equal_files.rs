//! Files that define one module name and hold the same text: two source roots, a module beside a
//! package of its name. Every place in one is at the same span of the same function in the other,
//! and each file has the reports of its own places (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

const OWNED: &str = "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.JOBS\", \"main.Queue.*\"]\nallowed-writers = [\"main.Queue.*\"]\n";

const WRITES: &str = "JOBS: list[int] = []


class Queue:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.size = 0


def main(queue: Queue) -> None:
    JOBS.append(1)
    queue.items.append(1)
    queue.size = 1
";

/// The lines of [`WRITES`] its contract reports.
const WRITTEN: [u64; 3] = [11, 12, 13];

const UPDATES: &str = "JOBS: list[int] = []\n\n\ndef update() -> None:\n    JOBS.append(1)\n";

/// A project with the configuration `config` and `text` at each of `files`.
fn project(name: &str, config: &str, files: &[&str], text: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", config);
    for file in files {
        p.write(file, text);
    }
    p
}

/// The reports of `rule` as JSON records, in a run with `args`.
fn records(p: &Project, rule: &str, args: &[&str]) -> Vec<Value> {
    let run = [&["--extend-select", rule, "--output-format", "json"], args].concat();
    let (code, stdout, stderr) = p.check(&run);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of_rule = |d: &Value| d["rule_code"] == rule;
    diags.into_iter().filter(of_rule).collect()
}

/// `(path, line)` of every report of `rule`.
fn places(p: &Project, rule: &str) -> Vec<(String, u64)> {
    (records(p, rule, &[]).iter())
        .map(|d| {
            let path = d["path"].as_str().unwrap().replace('\\', "/");
            (path, d["line"].as_u64().unwrap())
        })
        .collect()
}

/// `lines` of each of `files`, in the order of the reports.
fn each(files: &[&str], lines: &[u64]) -> Vec<(String, u64)> {
    (files.iter())
        .flat_map(|f| lines.iter().map(|&line| ((*f).to_owned(), line)))
        .collect()
}

/// A `write-owners` contract `jobs` of `targets` with the key `owners`.
fn owned(targets: &str, owners: &str) -> String {
    format!("[[write-owners]]\nname = \"jobs\"\ntargets = [{targets}]\n{owners}\n")
}

fn roots(config: &str) -> String {
    format!("src = [\"a\", \"b\"]\n\n{config}")
}

#[test]
fn equal_files_of_two_source_roots_have_their_own_contract_reports() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_roots", &roots(OWNED), &files, WRITES);
    assert_eq!(places(&p, "MUT201"), each(&files, &WRITTEN));
    // Files that differ are no copies: the write of the module's name is read from the file heki
    // links the function to.
    p.write("a/main.py", &format!("#\n{WRITES}"));
    let mut moved = each(&files[..1], &[13, 14]);
    moved.extend(each(&files[1..], &WRITTEN));
    assert_eq!(places(&p, "MUT201"), moved);
}

#[test]
fn a_module_beside_a_package_of_its_name_has_its_own_contract_reports() {
    let files = ["main/__init__.py", "main.py"];
    let p = project("equal_package", OWNED, &files, WRITES);
    assert_eq!(places(&p, "MUT201"), each(&files, &WRITTEN));
}

#[test]
fn three_equal_files_have_three_reports_of_each_write() {
    let files = ["a/main.py", "b/main.py", "c/main.py"];
    let config = format!("src = [\"a\", \"b\", \"c\"]\n\n{OWNED}");
    let p = project("equal_three", &config, &files, WRITES);
    assert_eq!(places(&p, "MUT201"), each(&files, &WRITTEN));
}

#[test]
fn a_write_two_targets_name_is_one_report_per_equal_file() {
    let files = ["a/main.py", "b/main.py"];
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.Queue.size\", \"main.Queue.*\"]\nallowed-writers = [\"main.Queue.*\"]\n",
    );
    let p = project("equal_targets", &config, &files, WRITES);
    let of_size: Vec<Value> = (records(&p, "MUT201", &[]).into_iter())
        .filter(|d| d["line"] == 13)
        .collect();
    assert_eq!(of_size.len(), 2);
    for d in &of_size {
        assert_eq!(d["target"], "main.Queue.size");
        assert_eq!(d["contracts"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_baseline_holds_the_reports_of_each_equal_file() {
    let files = ["a/main.py", "b/main.py"];
    let config = format!("baseline = \"heki-baseline.toml\"\n{}", roots(OWNED));
    let p = project("equal_baseline", &config, &files, WRITES);
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    let baseline = p.read("heki-baseline.toml");
    for file in files {
        assert!(baseline.contains(file), "{file} in {baseline}");
    }
    let (code, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

const HASHED: &str = "class Key:
    def __init__(self, name: str) -> None:
        self.name = name

    def __hash__(self) -> int:
        return hash(self.name)

    def rename(self, name: str) -> None:
        self.name = name
";

const ITERATED: &str = "class Queue:
    def __init__(self) -> None:
        self.items: dict[str, int] = {}

    def drop(self, item: str) -> None:
        del self.items[item]

    def close(self) -> None:
        for item in self.items:
            self.drop(item)
";

/// Per rule, a text of the two files, the lines that add a violation, and the source roots whose
/// file reports it when it alone has them.
const NEW_VIOLATIONS: [(&str, &str, &str, &[&str]); 5] = [
    ("MUT201", WRITES, "    queue.size = 2\n", &["a", "b"]),
    // The writes of a name are read from the file heki links the function to.
    ("MUT201", WRITES, "    JOBS.append(2)\n", &["b"]),
    (
        "MUT107",
        HASHED,
        "\n    def clear(self) -> None:\n        self.name = \"\"\n",
        &["a", "b"],
    ),
    // One method of a name is judged, that of the first file.
    (
        "MUT113",
        ITERATED,
        "        for item in self.items:\n            self.drop(item)\n",
        &["a"],
    ),
    (
        "MUT113",
        ITERATED,
        "\n    def clear(self) -> None:\n        for item in self.items:\n            self.drop(item)\n",
        &["a", "b"],
    ),
];

/// An edit of one of two equal files ends the copy. The entries of the baseline that are not
/// needed until the files are equal again make no room for a new violation.
#[test]
fn a_new_violation_in_one_of_two_equal_files_is_over_the_baseline() {
    let config = format!("baseline = \"heki-baseline.toml\"\n{}", roots(OWNED));
    for (i, (rule, text, more, changed)) in NEW_VIOLATIONS.into_iter().enumerate() {
        for root in changed {
            let files = ["a/main.py", "b/main.py"];
            let p = project(&format!("equal_ratchet_{i}_{root}"), &config, &files, text);
            assert_eq!(
                p.check(&["--extend-select", rule, "--update-baseline"]).0,
                0
            );
            let edited = format!("{root}/main.py");
            p.write(&edited, &format!("{text}{more}"));
            let run = ["--extend-select", rule, "--output-format", "concise"];
            let (code, stdout, stderr) = p.check(&run);
            let of_edited = |line: &str| line.starts_with(&edited) && line.contains(rule);
            assert_eq!(code, 1, "{rule} {edited}: {more}{stdout}{stderr}");
            assert!(stdout.lines().all(of_edited), "{edited}: {stdout}");
        }
    }
}

#[test]
fn sarif_tells_the_reports_of_equal_files_apart() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_sarif", &roots(OWNED), &files, WRITES);
    let (_, stdout, _) = p.heki(&["check", "--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    let mut prints: Vec<&str> = (sarif["runs"][0]["results"].as_array().unwrap().iter())
        .filter(|r| r["ruleId"] == "MUT201")
        .map(|r| {
            (r["partialFingerprints"]["hekiBaselineKey/v1"].as_str()).expect("a report has one")
        })
        .collect();
    prints.sort_unstable();
    prints.dedup();
    // The two writes of `main.Queue.*` in a file have one key.
    let of_file = |file| ["JOBS", "Queue.*"].map(|t| format!("{file}|main|MUT201|main.{t}"));
    let expected: Vec<String> = files.into_iter().flat_map(of_file).collect();
    assert_eq!(prints, expected);
}

#[test]
fn a_fix_rewrites_each_equal_file() {
    let files = ["a/main.py", "b/main.py"];
    let text = format!(
        "{WRITES}\n\ndef doubled(items: list[int]) -> list[int]:\n    out: list[int] = []\n    for item in items:\n        out = out + [item * 2]\n    return out\n"
    );
    let p = project("equal_fix", &roots(OWNED), &files, &text);
    p.heki(&["check", "--fix"]);
    let fixed = text.replace("out = out + [item * 2]", "out.append(item * 2)");
    for file in files {
        assert_eq!(p.read(file), fixed, "{file}");
    }
    assert_eq!(places(&p, "MUT201"), each(&files, &WRITTEN));
}

#[test]
fn a_write_of_a_name_in_a_class_body_belongs_to_the_class_in_each_equal_file() {
    let config = owned("\"main.JOBS\"", "allowed-writers = [\"main.Owner\"]");
    let files = ["a/main.py", "b/main.py"];
    let text = "JOBS: list[int] = []\n\n\nclass Owner:\n    JOBS.append(1)\n\n\nclass Other:\n    JOBS.append(2)\n";
    let p = project("equal_class_body", &roots(&config), &files, text);
    assert_eq!(places(&p, "MUT201"), each(&files, &[9]));
}

#[test]
fn a_write_of_a_name_holds_the_lock_in_each_equal_file() {
    let config = owned("\"main.JOBS\"", "guarded-by = \"main.LOCK\"");
    let text = "import threading\n\nLOCK = threading.Lock()\nJOBS: list[int] = []\n\n\ndef main() -> None:\n    with LOCK:\n        JOBS.append(1)\n    JOBS.append(2)\n";
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_guarded", &roots(&config), &files, text);
    assert_eq!(places(&p, "MUT201"), each(&files, &[10]));
}

/// The calls of a function run the one of the file heki links its name to: the report there names
/// them, and a change of the caller is a change of that report alone.
#[test]
fn a_caller_enters_the_file_heki_links_and_no_copy_of_it() {
    let config = owned("\"main.JOBS\"", "allowed-writers = [\"main.owner\"]");
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_entered", &roots(&config), &files, UPDATES);
    p.write(
        "a/use.py",
        "from main import update\n\n\ndef call() -> None:\n    update()\n",
    );
    let found = records(&p, "MUT201", &[]);
    let callers = |d: &Value| d["related"].as_array().unwrap().len();
    assert_eq!(found.iter().map(callers).collect::<Vec<_>>(), [0, 1]);
    let touched = records(&p, "MUT201", &["--touched", "a/use.py"]);
    let paths: Vec<&Value> = touched.iter().map(|d| &d["path"]).collect();
    assert_eq!(paths, ["b/main.py"]);
}

/// A private helper hands its writes to its callers. A call runs the function of one of the
/// files, the one heki links the name to, and is reported there.
#[test]
fn a_write_in_a_private_helper_is_reported_once_at_the_call_heki_links() {
    let text = "JOBS: list[int] = []\n\n\ndef _put() -> None:\n    JOBS.append(1)\n\n\ndef main() -> None:\n    _put()\n";
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.JOBS\"]\nallowed-writers = [\"main.owner\"]\n",
    );
    let p = project("equal_helper", &config, &["a/main.py", "b/main.py"], text);
    let found = records(&p, "MUT201", &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["line"], 9);
    assert!(found[0].get("sites").is_none(), "{}", found[0]);
}

#[test]
fn equal_files_have_their_own_reports_of_a_container_changed_while_iterated() {
    let files = ["a/main.py", "b/main.py"];
    let text = "class Subscriptions:
    def __init__(self) -> None:
        self.nodes: dict[str, int] = {}
        self._cycler = self._cycle()

    def _cycle(self):
        while self.nodes:
            for node in self.nodes:
                yield node

    def next_subscriber(self) -> object:
        return next(self._cycler, None)

    def drop(self, node: str) -> None:
        del self.nodes[node]

    def close(self) -> None:
        for node in self.nodes:
            self.drop(node)
";
    let p = project("equal_iterated", &roots(""), &files, text);
    assert_eq!(places(&p, "MUT113"), each(&files, &[8, 19]));
    for d in records(&p, "MUT113", &[]) {
        let related = d["related"].as_array().unwrap();
        assert!(!related.is_empty(), "{d}");
        assert!(related.iter().all(|r| r["path"] == d["path"]), "{d}");
    }
}

#[test]
fn equal_files_have_their_own_reports_of_a_hashed_attribute_changed() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_hashed", &roots(""), &files, HASHED);
    assert_eq!(places(&p, "MUT107"), each(&files, &[9]));
}

/// The reports of `rule` where `main/__init__.py`, which heki links the names of the module to,
/// and `main.py` hold `linked` and `other`.
fn differing(name: &str, (config, rule): (&str, &str), linked: &str, other: &str) -> Reports {
    let p = project(name, config, &["main/__init__.py"], linked);
    p.write("main.py", other);
    places(&p, rule)
}

type Reports = Vec<(String, u64)>;

#[test]
fn a_write_of_a_name_is_none_of_a_file_that_differs() {
    let config = owned("\"main.JOBS\"", "allowed-writers = [\"main.owner\"]");
    let quiet = UPDATES.replace("JOBS.append(1)", "print(JOBS, 1)");
    let call = "\n\ndef call() -> None:\n    update()\n";
    let p = project(
        "differ_names",
        &config,
        &["main/__init__.py"],
        &(quiet + call),
    );
    p.write("main.py", UPDATES);
    assert_eq!(places(&p, "MUT201"), []);
    let touched = ["--touched", "main/__init__.py"];
    assert_eq!(records(&p, "MUT201", &touched), Vec::<Value>::new());
}

/// The allowed caller calls the helper of the package, which writes nothing: its entry is used by
/// no write.
#[test]
fn an_allowed_caller_is_used_by_no_write_of_a_file_that_differs() {
    let owners = "allowed-writers = [\"main.owner\"]\nunused-allowances = \"error\"";
    let config = owned("\"main.JOBS\"", owners);
    let writes = UPDATES.replace("update", "_put");
    let quiet = writes.replace("JOBS.append(1)", "print(JOBS, 1)");
    let owner = "\n\ndef owner() -> None:\n    _put()\n";
    let p = project(
        "differ_used",
        &config,
        &["main/__init__.py"],
        &(quiet + owner),
    );
    p.write("main.py", &writes);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stderr.contains("main.owner"), "{stdout}{stderr}");
}

#[test]
fn a_write_under_a_lock_is_reported_as_the_linked_file_holds_it() {
    let config = owned(
        "\"main.Counter.count\"",
        "guarded-by = \"main.Counter.guard\"",
    );
    let other = "import threading


class Counter:
    def __init__(self) -> None:
        self.guard = threading.Lock()
        self.other = threading.Lock()
        self.count = 0

    def add(self) -> None:
        with self.other:
            self.count += 1
";
    let guarded = other.replace("with self.other", "with self.guard");
    let of = (config.as_str(), "MUT201");
    let both = each(&["main/__init__.py", "main.py"], &[12]);
    assert_eq!(differing("differ_lock", of, other, &guarded), both);
    assert_eq!(differing("differ_lock_held", of, &guarded, other), []);
}

/// The report of the second file is there whether or not the two writes are at one place.
#[test]
fn a_write_in_a_class_body_is_reported_as_the_class_of_the_linked_file_makes_it() {
    let config = owned(
        "\"main.Counter.count\"",
        "allowed-writers = [\"main.Owner\"]",
    );
    let owner = "class Counter:\n    count: int = 0\n\n\nclass Owner:\n    Counter.count = 1\n";
    let other = owner.replace("Owner", "Other");
    let of = (config.as_str(), "MUT201");
    let files = ["main/__init__.py", "main.py"];
    let both = each(&files, &[6]);
    assert_eq!(differing("differ_body", of, &other, owner), both);
    let moved = [each(&files[..1], &[6]), each(&files[1..], &[7])].concat();
    let below = format!("\n{owner}");
    assert_eq!(differing("differ_body_moved", of, &other, &below), moved);
    assert_eq!(differing("differ_body_owner", of, owner, &other), []);
}

#[test]
fn a_hash_of_one_file_makes_no_report_in_a_file_without_it() {
    let text = "class Key:
    def __init__(self, name: str) -> None:
        self.name = name

    def rename(self, name: str) -> None:
        self.name = name

";
    let hashed = format!("{text}    def __hash__(self) -> int:\n        return hash(self.name)\n");
    let unhashed = format!("{text}    __hash__ = None\n");
    let found = differing("differ_hash", ("", "MUT107"), &hashed, &unhashed);
    assert_eq!(found, [("main/__init__.py".to_owned(), 6)]);
}

#[test]
fn a_loop_is_not_reported_for_the_change_the_method_makes_in_another_file() {
    let changing = "class Nodes:
    def __init__(self) -> None:
        self.nodes: dict[str, int] = {}

    def drop(self, node: str) -> None:
        del self.nodes[node]

    def close(self) -> None:
        for node in self.nodes:
            self.drop(node)
";
    let quiet = changing.replace("del self.nodes[node]", "print(self, node)");
    let of = ("", "MUT113");
    let linked = [("main/__init__.py".to_owned(), 10)];
    assert_eq!(differing("differ_loop", of, changing, &quiet), linked);
    assert_eq!(differing("differ_loop_quiet", of, &quiet, changing), []);
}

#[test]
fn a_generator_is_not_reported_for_the_object_another_file_keeps() {
    let kept = "class Nodes:
    def __init__(self) -> None:
        self.nodes: dict[str, int] = {}
        self.kept = self._cycle()

    def _cycle(self):
        for node in self.nodes:
            yield node

    def drop(self, node: str) -> None:
        del self.nodes[node]
";
    let unused = kept.replace("self._cycle()", "self.drop");
    let of = ("", "MUT113");
    let linked = [("main/__init__.py".to_owned(), 7)];
    assert_eq!(differing("differ_generator", of, kept, &unused), linked);
    assert_eq!(differing("differ_generator_unused", of, &unused, kept), []);
}

/// One text imports two locks: `.locks` is a module of the package in `main/__init__.py`, and the
/// one beside `main.py` there.
#[test]
fn equal_texts_whose_relative_imports_differ_are_no_copies() {
    let config = owned("\"main.JOBS\"", "guarded-by = \"locks.LOCK\"");
    let text = "from .locks import LOCK

JOBS: list[int] = []


def main() -> None:
    with LOCK:
        JOBS.append(1)
";
    let files = ["main/__init__.py", "main.py"];
    let p = project("differ_imports", &config, &files, text);
    let locks = "import threading\n\nLOCK = threading.Lock()\n";
    p.write("main/locks.py", locks).write("locks.py", locks);
    assert_eq!(places(&p, "MUT201"), each(&files[..1], &[8]));
}
