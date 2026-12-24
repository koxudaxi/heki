//! What a program reads of a report beside its message: where the reported code ends, in the
//! JSON output (byte columns) and in SARIF (UTF-16 columns), and which contracts it is of. End to
//! end, through the real binary, which `Project::heki` runs without a cache and with one.

mod common;

use common::{Project, heki_command, output};
use serde_json::{Value, json};

/// The reports of `heki check` in `p` with `args`, as the JSON output writes them.
fn reports(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&[args, &["--output-format", "json"]].concat());
    assert_eq!(code, 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

fn sarif_results(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&[args, &["--output-format", "sarif"]].concat());
    assert_eq!(code, 1, "{stdout}{stderr}");
    let sarif: Value = serde_json::from_str(&stdout).unwrap();
    sarif["runs"][0]["results"].as_array().unwrap().clone()
}

/// `(line, column, end_line, end_column)` of a report or a related location.
fn place(of: &Value) -> [u64; 4] {
    ["line", "column", "end_line", "end_column"].map(|key| of[key].as_u64().unwrap())
}

/// `(startLine, startColumn, endLine, endColumn)` of a SARIF result or related location.
fn region(of: &Value) -> [u64; 4] {
    let region = &of["physicalLocation"]["region"];
    ["startLine", "startColumn", "endLine", "endColumn"].map(|key| region[key].as_u64().unwrap())
}

/// U+00E9, U+8A9E and U+1F600: 9 bytes, 3 characters, 4 UTF-16 code units.
const WIDE: &str = "\u{e9}\u{8a9e}\u{1f600}";

/// Two calls over two lines each, with [`WIDE`] before both ends of each.
fn wide_calls() -> String {
    format!(
        "\
import time


def pause(n):
    s = \"{WIDE}\"; time.sleep(
        len(\"{WIDE}\"))


async def go():
    s = \"{WIDE}\"; pause(
        \"{WIDE}\"); s = 1
"
    )
}

#[test]
fn a_report_ends_after_the_last_byte_of_its_span() {
    let source = wide_calls();
    let p = Project::new("json_ends");
    p.write("app.py", &source);
    let [report] = &reports(&p, &["--select", "EFF101"])[..] else {
        panic!("one report")
    };
    assert_eq!(place(report), [10, 22, 11, 21]);
    let related = report["related"].as_array().unwrap();
    assert_eq!(related.len(), 2, "{report:#}");
    assert_eq!(place(&related[0]), [10, 22, 11, 21]);
    assert_eq!(place(&related[1]), [5, 22, 6, 26]);
    // The position after the last byte of `span`.
    let end = report["span"]["end"].as_u64().unwrap();
    assert!(source.as_bytes()[..usize::try_from(end).unwrap()].ends_with(b"\")"));

    let [result] = &sarif_results(&p, &["--select", "EFF101"])[..] else {
        panic!("one result")
    };
    assert_eq!(region(&result["locations"][0]), [10, 17, 11, 16]);
    assert_eq!(region(&result["relatedLocations"][1]), [5, 17, 6, 21]);
}

#[test]
fn a_report_of_a_file_that_does_not_parse_has_an_end() {
    let p = Project::new("json_ends_syntax");
    p.write("app.py", &format!("s = \"{WIDE}\"; def f(:\n    pass\n"));
    for report in reports(&p, &[]) {
        let [line, column, end_line, end_column] = place(&report);
        let span = &report["span"];
        let length = span["end"].as_u64().unwrap() - span["start"].as_u64().unwrap();
        assert_eq!(line, 1, "{report:#}");
        assert_eq!(
            (end_line, end_column),
            (line, column + length),
            "{report:#}"
        );
    }
}

/// The places of a configuration have no span, so they have no end.
#[test]
fn a_contract_location_has_no_end() {
    let p = owned_model();
    let result = &sarif_results(&p, &["--select", "MUT201", "--ignore", "EFF201"])[0];
    let table = &result["relatedLocations"][0]["physicalLocation"];
    assert_eq!(table["artifactLocation"]["uri"], "pyproject.toml");
    assert_eq!(table["region"], json!({ "startLine": 4, "startColumn": 1 }));
}

/// A write two `write-owners` contracts forbid, one of them without a `name`, and a blocking
/// call no contract is about.
fn owned_model() -> Project {
    let p = Project::new("json_contracts");
    p.write(
        "pyproject.toml",
        "\
[project]
name = \"t\"

[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"app.Model.fields\"]
allowed-writers = [\"app.Model.*\"]

[[tool.heki.write-owners]]
targets = [\"app.Model.*\"]
allowed-writers = [\"app.Model.*\"]

[[tool.heki.effect-boundaries]]
name = \"pure\"
scopes = [\"app.outside\"]
forbid-writes = [\"app.Model.fields\"]
",
    )
    .write(
        "app.py",
        "\
import time


class Model:
    def __init__(self) -> None:
        self.fields: list[int] = []


def outside(m: Model) -> None:
    m.fields = [1]


async def go() -> None:
    time.sleep(1)
",
    );
    p
}

#[test]
fn a_report_names_each_contract_it_is_of() {
    let p = owned_model();
    let found = reports(&p, &["--select", "MUT201,EFF201,EFF101"]);
    let contracts: Vec<_> = (found.iter())
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d.get("contracts").cloned(),
            )
        })
        .collect();
    assert_eq!(
        contracts,
        [
            (
                "EFF201",
                Some(json!([{ "kind": "effect-boundaries", "name": "pure" }]))
            ),
            (
                "MUT201",
                Some(json!([
                    { "kind": "write-owners", "name": "fields" },
                    { "kind": "write-owners", "name": "app.Model.*" },
                ]))
            ),
            // A report of no contract has no such field.
            ("EFF101", None),
        ]
    );
}

/// `--watch` writes each result on one line; without it the array is indented.
#[test]
fn only_the_watch_writes_the_array_on_one_line() {
    let p = owned_model();
    let args = ["check", "--output-format", "json"];
    let (_, check, _) = output(heki_command().args(args).current_dir(&p.dir));
    assert!(
        check.starts_with("[\n  {\n    \"path\": \"app.py\",\n"),
        "{check}"
    );
    let mut watch = heki_command();
    watch.args(args).arg("--watch").current_dir(&p.dir);
    let (_, watched, _) = output(watch.env("HEKI_WATCH_MAX_RUNS", "0"));
    assert_eq!(watched.lines().count(), 1, "{watched}");
    let parsed = |text: &str| serde_json::from_str::<Value>(text).unwrap();
    assert_eq!(parsed(&watched), parsed(&check));
}
