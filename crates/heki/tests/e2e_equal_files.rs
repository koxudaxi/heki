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

/// A project with the configuration `config` and `text` at each of `files`.
fn project(name: &str, config: &str, files: &[&str], text: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", config);
    for file in files {
        p.write(file, text);
    }
    p
}

/// The reports of `rule` as JSON records.
fn records(p: &Project, rule: &str) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--extend-select", rule, "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of_rule = |d: &Value| d["rule_code"] == rule;
    diags.into_iter().filter(of_rule).collect()
}

/// `(path, line)` of every report of `rule`.
fn places(p: &Project, rule: &str) -> Vec<(String, u64)> {
    (records(p, rule).iter())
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

fn roots(config: &str) -> String {
    format!("src = [\"a\", \"b\"]\n\n{config}")
}

#[test]
fn equal_files_of_two_source_roots_have_their_own_contract_reports() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_roots", &roots(OWNED), &files, WRITES);
    assert_eq!(places(&p, "MUT201"), each(&files, &WRITTEN));
    // A line above the writes of one file moves its reports and no other.
    p.write("a/main.py", &format!("#\n{WRITES}"));
    let mut moved = each(&files[..1], &WRITTEN.map(|line| line + 1));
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

/// `heki inspect --contracts` counts the places of every file.
#[test]
fn a_contract_counts_the_places_of_each_equal_file() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_places", &roots(OWNED), &files, WRITES);
    let args = ["inspect", "--contracts", "--output-format", "json"];
    let (code, stdout, stderr) = p.heki(&args);
    assert_eq!(code, 0, "{stderr}");
    let view: Value = serde_json::from_str(&stdout).unwrap();
    let jobs = &view["contracts"][0];
    assert_eq!(jobs["violations"], 6, "{jobs}");
}

#[test]
fn a_write_two_targets_name_is_one_report_per_equal_file() {
    let files = ["a/main.py", "b/main.py"];
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.Queue.size\", \"main.Queue.*\"]\nallowed-writers = [\"main.Queue.*\"]\n",
    );
    let p = project("equal_targets", &config, &files, WRITES);
    let of_size: Vec<Value> = (records(&p, "MUT201").into_iter())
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
    // One more write in one file is over the count of that file.
    p.write("b/main.py", &format!("{WRITES}    queue.size = 2\n"));
    let (code, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert!(stdout.contains("b/main.py:14:5: MUT201"), "{stdout}");
    assert!(!stdout.contains("a/main.py"), "{stdout}");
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
fn a_write_of_a_name_in_a_class_body_belongs_to_the_class_of_its_own_file() {
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.JOBS\"]\nallowed-writers = [\"main.Owner\"]\n",
    );
    let files = ["a/main.py", "b/main.py"];
    let text = "JOBS: list[int] = []\n\n\nclass Owner:\n    JOBS.append(1)\n\n\nclass Other:\n    JOBS.append(2)\n";
    let p = project("equal_class_body", &config, &files, text);
    assert_eq!(places(&p, "MUT201"), each(&files, &[9]));
    // The classes of the files stand at other places.
    p.write(
        "a/main.py",
        &text.replacen("\n\n\n", "\n\n\nX = 1\n\n\n", 1),
    );
    let mut moved = each(&files[..1], &[12]);
    moved.extend(each(&files[1..], &[9]));
    assert_eq!(places(&p, "MUT201"), moved);
}

#[test]
fn a_write_of_a_name_holds_the_lock_of_its_own_file() {
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.JOBS\"]\nguarded-by = \"main.LOCK\"\n",
    );
    let text = "import threading\n\nLOCK = threading.Lock()\nJOBS: list[int] = []\n\n\ndef main() -> None:\n    with LOCK:\n        JOBS.append(1)\n";
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_guarded", &config, &files, text);
    assert_eq!(places(&p, "MUT201"), []);
    // Only the write of `a` is without it, whichever file the calls of `main` run.
    let unlocked = text.replace("    with LOCK:\n        JOBS", "    if LOCK:\n        JOBS");
    for (unlocked_in, locked_in) in [(files[0], files[1]), (files[1], files[0])] {
        p.write(unlocked_in, &unlocked).write(locked_in, text);
        assert_eq!(places(&p, "MUT201"), each(&[unlocked_in], &[9]));
    }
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
    let found = records(&p, "MUT201");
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
}

#[test]
fn equal_files_have_their_own_reports_of_a_hashed_attribute_changed() {
    let files = ["a/main.py", "b/main.py"];
    let text = "class Key:
    def __init__(self, name: str) -> None:
        self.name = name

    def __hash__(self) -> int:
        return hash(self.name)

    def rename(self, name: str) -> None:
        self.name = name
";
    let p = project("equal_hashed", &roots(""), &files, text);
    assert_eq!(places(&p, "MUT107"), each(&files, &[9]));
}
