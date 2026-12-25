//! Two files that define one module name: two source roots, a module beside a package of its name.
//! Where their texts are equal, every place in one is at the same span of the same function in the
//! other, and the writes in each have their own reports (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

const OWNED: &str = "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.Queue.*\"]\nallowed-writers = [\"main.Queue.*\"]\n";

const WRITES: &str = "class Queue:
    def __init__(self) -> None:
        self.items: list[int] = []
        self.size = 0


def main(queue: Queue) -> None:
    queue.items.append(1)
    queue.size = 1
";

/// The lines of [`WRITES`] its contract reports.
const WRITTEN: [u64; 2] = [8, 9];

/// A project with the configuration `config` and `text` at each of `files`.
fn project(name: &str, config: &str, files: &[&str], text: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", config);
    for file in files {
        p.write(file, text);
    }
    p
}

/// The `MUT201` reports as JSON records.
fn records(p: &Project) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let of_rule = |d: &Value| d["rule_code"] == "MUT201";
    diags.into_iter().filter(of_rule).collect()
}

/// `(path, line)` of every `MUT201` report.
fn places(p: &Project) -> Vec<(String, u64)> {
    (records(p).iter())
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
fn the_files_of_two_source_roots_have_their_own_reports() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_roots", &roots(OWNED), &files, WRITES);
    assert_eq!(places(&p), each(&files, &WRITTEN));
    // The same places in another text, and other places.
    p.write("a/main.py", &format!("{WRITES}# Jobs.\n"));
    assert_eq!(places(&p), each(&files, &WRITTEN));
    p.write("a/main.py", &format!("# Jobs.\n{WRITES}"));
    let mut moved = each(&files[..1], &WRITTEN.map(|line| line + 1));
    moved.extend(each(&files[1..], &WRITTEN));
    assert_eq!(places(&p), moved);
}

#[test]
fn a_module_beside_a_package_of_its_name_has_its_own_reports() {
    let files = ["main/__init__.py", "main.py"];
    let p = project("equal_package", OWNED, &files, WRITES);
    assert_eq!(places(&p), each(&files, &WRITTEN));
}

#[test]
fn three_files_have_three_reports_of_each_write() {
    let files = ["a/main.py", "b/main.py", "c/main.py"];
    let config = format!("src = [\"a\", \"b\", \"c\"]\n\n{OWNED}");
    let p = project("equal_three", &config, &files, WRITES);
    assert_eq!(places(&p), each(&files, &WRITTEN));
}

#[test]
fn a_write_two_targets_name_is_one_report_per_file() {
    let files = ["a/main.py", "b/main.py"];
    let config = roots(
        "[[write-owners]]\nname = \"jobs\"\ntargets = [\"main.Queue.size\", \"main.Queue.*\"]\nallowed-writers = [\"main.Queue.*\"]\n",
    );
    let p = project("equal_targets", &config, &files, WRITES);
    let of_size: Vec<Value> = (records(&p).into_iter())
        .filter(|d| d["line"] == 9)
        .collect();
    assert_eq!(of_size.len(), 2);
    for d in &of_size {
        assert_eq!(d["target"], "main.Queue.size");
        assert_eq!(d["contracts"].as_array().unwrap().len(), 1);
    }
}

/// The entry of one file makes no room for a new write in it or in the other, whether the files
/// are equal or not when the baseline is made.
#[test]
fn a_new_write_in_one_of_two_files_is_over_the_baseline() {
    let config = format!("baseline = \"heki-baseline.toml\"\n{}", roots(OWNED));
    let files = ["a/main.py", "b/main.py"];
    for (n, note) in ["", "# Jobs.\n"].into_iter().enumerate() {
        for edited in files {
            let name = format!("equal_ratchet_{n}_{}", &edited[..1]);
            let p = project(&name, &config, &files, WRITES);
            p.write("a/main.py", &format!("{WRITES}{note}"));
            assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
            let baseline = p.read("heki-baseline.toml");
            for file in files {
                assert!(baseline.contains(file), "{file} in {baseline}");
            }
            let (code, stdout, stderr) = p.heki(&["check"]);
            assert_eq!(code, 0, "{stdout}{stderr}");
            p.write(edited, &format!("{WRITES}    queue.size = 2\n"));
            let (code, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
            assert_eq!(code, 1, "{edited}: {stdout}{stderr}");
            assert!(
                stdout.contains(&format!("{edited}:10:5: MUT201")),
                "{stdout}"
            );
            assert!(
                stdout.lines().all(|line| line.starts_with(edited)),
                "{edited}: {stdout}"
            );
        }
    }
}

#[test]
fn sarif_tells_the_reports_of_the_files_apart() {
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
    prints.dedup();
    // The two writes in a file have one key.
    assert_eq!(
        prints,
        files.map(|f| format!("{f}|main|MUT201|main.Queue.*"))
    );
}

/// `heki inspect --contracts` counts the writes the reports stand for, as the baseline does.
#[test]
fn a_contract_counts_the_writes_of_each_file() {
    let files = ["a/main.py", "b/main.py"];
    let p = project("equal_places", &roots(OWNED), &files, WRITES);
    let args = ["inspect", "--contracts", "--output-format", "json"];
    let (code, stdout, stderr) = p.heki(&args);
    assert_eq!(code, 0, "{stderr}");
    let view: Value = serde_json::from_str(&stdout).unwrap();
    let jobs = &view["contracts"][0];
    assert_eq!(jobs["checked_sites"], 4, "{jobs}");
    assert_eq!(jobs["violations"], 4, "{jobs}");
}
