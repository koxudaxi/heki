//! Conditions of a run that are not reports on the analyzed code, in every output format: the
//! configuration and baseline entries a setting judges (`unmatched-contract-entries`,
//! `unused-allowances`, `report-unused-suppressions`) and the files a run could not parse.
//! Every format writes them to stderr. JSON output also has a record for each that fails the run,
//! GitHub output writes an annotation at the entry, and SARIF lists them as notifications of the
//! run's invocation, which did not execute successfully when one of them is an error.

mod common;

use common::Project;
use serde_json::{Value, json};

/// A write-owners contract whose target names nothing, and a group no contract uses.
const UNMATCHED: &str = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n\n[tool.heki.groups]\nunused = [\"x\"]\n\n[[tool.heki.write-owners]]\ntargets = [\"pkg.m.Model.missing\"]\nallowed-writers = [\"pkg.m.writer\"]\n";

const MODEL: &str = "class Model:\n    def __init__(self) -> None:\n        self.fields = 1\n\n\ndef writer(m: Model) -> None:\n    m.fields = 2\n";

fn unmatched_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", UNMATCHED)
        .write("pkg/__init__.py", "")
        .write("pkg/m.py", MODEL);
    p
}

fn invocation(stdout: &str) -> Value {
    let sarif: Value = serde_json::from_str(stdout).unwrap();
    sarif["runs"][0]["invocations"][0].clone()
}

#[test]
fn an_unmatched_contract_entry_is_a_failed_configuration_notification_in_sarif() {
    let p = unmatched_project("notices_unmatched_sarif");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "sarif"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let invocation = invocation(&stdout);
    assert_eq!(invocation["executionSuccessful"], false, "{stdout}");
    assert_eq!(invocation["toolExecutionNotifications"], json!([]));
    let notices = invocation["toolConfigurationNotifications"]
        .as_array()
        .unwrap();
    assert_eq!(notices.len(), 2, "{stdout}");
    let group = &notices[0];
    assert_eq!(group["level"], "error");
    assert_eq!(
        group["descriptor"],
        json!({ "id": "unmatched-contract-entries" })
    );
    assert_eq!(
        group["message"]["text"],
        "the group `unused` (pyproject.toml:8) is used by no contract"
    );
    assert_eq!(
        group["locations"][0]["physicalLocation"],
        json!({
            "artifactLocation": { "uri": "pyproject.toml", "uriBaseId": "%SRCROOT%" },
            "region": { "startLine": 8, "startColumn": 1 }
        })
    );
    let entry = &notices[1];
    assert!(
        entry["message"]["text"]
            .as_str()
            .unwrap()
            .contains("`pkg.m.Model.missing`"),
        "{stdout}"
    );
    assert_eq!(
        entry["locations"][0]["physicalLocation"]["region"]["startLine"], 11,
        "{stdout}"
    );
    // The log still names them, as in every format.
    assert!(
        stderr.contains("error: the group `unused` (pyproject.toml:8) is used by no contract"),
        "{stderr}"
    );
}

#[test]
fn an_unmatched_contract_entry_is_an_annotation_in_github_output() {
    let p = unmatched_project("notices_unmatched_github");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "github"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 2, "{stdout}");
    assert_eq!(
        lines[0],
        "::error file=pyproject.toml,line=8,col=1,title=heki unmatched-contract-entries::the group `unused` (pyproject.toml:8) is used by no contract"
    );
    assert!(
        lines[1].starts_with(
            "::error file=pyproject.toml,line=11,col=1,title=heki unmatched-contract-entries::"
        ),
        "{stdout}"
    );
}

#[test]
fn json_output_has_the_failing_notices_and_text_output_keeps_them_on_stderr() {
    let p = unmatched_project("notices_unmatched_text_json");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let records: Value = serde_json::from_str(&stdout).unwrap();
    let place = |r: &Value| (r["rule_code"].clone(), r["path"].clone(), r["line"].clone());
    let notice = |line: u32| {
        (
            json!("unmatched-contract-entries"),
            json!("pyproject.toml"),
            json!(line),
        )
    };
    let places: Vec<_> = records.as_array().unwrap().iter().map(place).collect();
    assert_eq!(places, [notice(8), notice(11)], "{stdout}");
    assert!(stderr.contains("error: `targets` entry"), "{stderr}");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(
        stderr.contains("Found 0 diagnostic(s) in 2 file(s); the errors above fail the run."),
        "{stderr}"
    );
    // A file it cannot read adds its count, and the notices still fail the run.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.write("pkg/locked.py", "x = 1\n");
        let locked = p.dir.join("pkg/locked.py");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A process that reads every file anyway (root) cannot see the failure.
        if std::fs::read(&locked).is_err() {
            let (code, _, stderr) = p.heki(&["check", "--no-cache", "--output-format", "concise"]);
            assert_eq!(code, 2, "{stderr}");
            assert!(
                stderr.contains(
                    "Found 0 diagnostic(s) in 2 file(s); 1 file(s) could not be analyzed, \
                     and the errors above fail the run."
                ),
                "{stderr}"
            );
        }
    }
}

#[test]
fn a_warning_notice_leaves_the_execution_successful() {
    let p = unmatched_project("notices_warning");
    p.write(
        "pyproject.toml",
        &UNMATCHED.replace("entries = \"error\"", "entries = \"warning\""),
    );
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "sarif"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let invocation = invocation(&stdout);
    assert_eq!(invocation["executionSuccessful"], true, "{stdout}");
    assert_eq!(
        invocation["toolConfigurationNotifications"][0]["level"],
        "warning"
    );
    let (code, stdout, _) = p.heki(&["check", "--output-format", "github"]);
    assert_eq!(code, 0);
    assert!(
        stdout.starts_with("::warning file=pyproject.toml,line=8,col=1,"),
        "{stdout}"
    );
}

#[test]
fn an_unused_allowance_is_a_notice_at_its_entry() {
    let p = Project::new("notices_unused_allowance");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"quiet\"\nscopes = [\"pkg.scope\"]\nforbid = [\"sleep\"]\nallow-calls = [\"pkg.helpers\"]\nunused-allowances = \"error\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/helpers.py", "def nap() -> None:\n    pass\n")
    .write("pkg/scope.py", "def run() -> None:\n    pass\n");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "sarif"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let invocation = invocation(&stdout);
    assert_eq!(invocation["executionSuccessful"], false, "{stdout}");
    let notice = &invocation["toolConfigurationNotifications"][0];
    assert_eq!(notice["descriptor"]["id"], "unused-allowances", "{stdout}");
    assert_eq!(
        notice["locations"][0]["physicalLocation"]["region"]["startLine"], 11,
        "{stdout}"
    );
}

#[test]
fn a_baseline_entry_that_matched_no_report_is_a_notice_on_the_baseline_file() {
    let p = Project::new("notices_baseline_entry");
    p.write(
        "a.py",
        "import subprocess\n\n\nasync def handler() -> None:\n    subprocess.check_call([\"x\"])\n",
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    p.write("a.py", "async def handler() -> None:\n    pass\n")
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nreport-unused-suppressions = true\n",
        );
    let (code, stdout, stderr) =
        p.heki(&["check", "--baseline", "b.toml", "--output-format", "sarif"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    let invocation = invocation(&stdout);
    assert_eq!(invocation["executionSuccessful"], false, "{stdout}");
    let notice = &invocation["toolConfigurationNotifications"][0];
    assert_eq!(notice["descriptor"]["id"], "report-unused-suppressions");
    assert_eq!(
        notice["locations"][0]["physicalLocation"],
        json!({ "artifactLocation": { "uri": "b.toml", "uriBaseId": "%SRCROOT%" } })
    );
    let (code, stdout, _) = p.heki(&["check", "--baseline", "b.toml", "--output-format", "github"]);
    assert_eq!(code, 1);
    assert!(
        stdout.starts_with(
            "::error file=b.toml,title=heki report-unused-suppressions::baseline entry a.py::handler EFF101"
        ),
        "{stdout}"
    );
}

#[test]
fn a_file_that_does_not_parse_is_an_annotation_in_github_output() {
    let p = Project::new("notices_syntax_error_github");
    p.write("pkg/__init__.py", "")
        .write("pkg/bad.py", "def f(:\n    pass\n");
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "github"]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stdout.starts_with("::error file=pkg/bad.py,line=1,col="),
        "{stdout}"
    );
    assert!(
        stdout.contains(",title=heki invalid-syntax::syntax error"),
        "{stdout}"
    );
}
