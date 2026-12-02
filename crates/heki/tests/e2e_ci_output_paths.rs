//! The CI formats print paths from the checkout root, which GitHub resolves them from, however
//! deep the working directory is; the other formats print working-directory paths.

mod common;

use common::{Project, heki_command, init_repository, output};
use serde_json::Value;
use std::path::Path;

const API: &str = "import time\n\n\nasync def go():\n    time.sleep(1)\n";

/// A repository with a service in `services/payments`.
fn monorepo() -> Project {
    let p = Project::new("ci_output_paths");
    init_repository(&p.dir);
    p.write("services/payments/api.py", API);
    p
}

/// `heki check --output-format <format>` run in `services/payments`, with `GITHUB_WORKSPACE`
/// set to `workspace` when given.
fn run(p: &Project, format: &str, workspace: Option<&Path>) -> String {
    let mut command = heki_command();
    command
        .args(["check", "--output-format", format, "--fail-on", "warning"])
        .current_dir(p.dir.join("services/payments"));
    if let Some(workspace) = workspace {
        command.env("GITHUB_WORKSPACE", workspace);
    }
    let (code, stdout, stderr) = output(&mut command);
    assert_eq!(code, 1, "{stderr}");
    stdout
}

#[test]
fn github_paths_start_at_the_git_root() {
    let p = monorepo();
    let out = run(&p, "github", None);
    assert!(
        out.contains("::error file=services/payments/api.py,"),
        "{out}"
    );
}

#[test]
fn github_paths_start_at_the_workspace_when_it_is_set() {
    let p = monorepo();
    let workspace = p.dir.join("services");
    let out = run(&p, "github", Some(&workspace));
    assert!(out.contains("::error file=payments/api.py,"), "{out}");
}

#[test]
fn sarif_uris_are_relative_to_the_checkout_root() {
    let p = monorepo();
    let out = run(&p, "sarif", None);
    let sarif: Value = serde_json::from_str(&out).unwrap();
    let place = &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"];
    assert_eq!(
        place["artifactLocation"]["uri"], "services/payments/api.py",
        "{out}"
    );
    assert_eq!(place["artifactLocation"]["uriBaseId"], "%SRCROOT%");
    let workspace = p.dir.join("services");
    let out = run(&p, "sarif", Some(&workspace));
    let sarif: Value = serde_json::from_str(&out).unwrap();
    let place = &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"];
    assert_eq!(place["artifactLocation"]["uri"], "payments/api.py", "{out}");
}

#[test]
fn the_other_formats_keep_working_directory_paths() {
    let p = monorepo();
    for format in ["concise", "json"] {
        let out = run(&p, format, None);
        assert!(out.contains("api.py"), "{out}");
        assert!(!out.contains("services/payments"), "{format}: {out}");
    }
}

#[test]
fn without_a_workspace_or_a_repository_the_working_directory_is_the_base() {
    let p = Project::new("ci_output_paths_plain");
    p.write("services/payments/api.py", API);
    let out = run(&p, "github", None);
    assert!(out.contains("::error file=api.py,"), "{out}");
}

#[test]
fn a_file_outside_the_workspace_keeps_its_absolute_path() {
    let p = monorepo();
    p.write("services/other/keep.py", "x = 1\n");
    let out = run(&p, "github", Some(&p.dir.join("services/other")));
    // GitHub escapes `:` in a property value as `%3A`, so a Windows drive path starts `C%3A/`.
    let absolute = out.contains("::error file=/")
        || out
            .split("::error file=")
            .nth(1)
            .is_some_and(|rest| rest.as_bytes().get(1..5) == Some(b"%3A/".as_slice()));
    assert!(absolute, "{out}");
    assert!(out.contains("services/payments/api.py,"), "{out}");
}

/// SARIF names a file outside the workspace by its absolute uri, with no `uriBaseId`: the
/// checkout root cannot resolve it.
#[test]
fn a_sarif_file_outside_the_workspace_has_no_base() {
    let p = monorepo();
    p.write("services/other/keep.py", "x = 1\n");
    let out = run(&p, "sarif", Some(&p.dir.join("services/other")));
    let sarif: Value = serde_json::from_str(&out).unwrap();
    let place = &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"];
    let uri = place["artifactLocation"]["uri"].as_str().unwrap();
    assert!(uri.ends_with("/services/payments/api.py"), "{out}");
    assert!(!uri.starts_with("services/"), "{out}");
    assert!(
        place["artifactLocation"].get("uriBaseId").is_none(),
        "{out}"
    );
}

/// `--watch` reads the source lines of the shown paths from the checkout root, so a SARIF column
/// after a non-ASCII character is the one `heki check` writes.
#[test]
fn watch_sarif_columns_match_check_below_the_checkout_root() {
    let p = Project::new("ci_output_paths_watch");
    init_repository(&p.dir);
    p.write(
        "services/payments/api.py",
        "import time\n\n\nasync def go():\n    s = \"\u{e9}\"; time.sleep(1)\n",
    );
    let dir = p.dir.join("services/payments");
    let args = ["--output-format", "sarif", "--fail-on", "warning"];
    let (_, check, _) = output(heki_command().arg("check").args(args).current_dir(&dir));
    let (_, watch, _) = output(
        heki_command()
            .args(["check", "--watch"])
            .args(args)
            .current_dir(&dir)
            .env("HEKI_WATCH_MAX_RUNS", "0"),
    );
    assert_eq!(watch, check);
    assert!(check.contains("\"startColumn\""), "{check}");
}

/// The notices of a run name their files from the checkout root too: here a group of the
/// service's configuration that no contract uses.
#[test]
fn notices_name_their_files_from_the_checkout_root() {
    let p = monorepo();
    p.write(
        "services/payments/pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n\n[tool.heki.groups]\nunused = [\"x\"]\n",
    );
    let out = run(&p, "github", None);
    assert!(
        out.contains("::error file=services/payments/pyproject.toml,line=8,"),
        "{out}"
    );
    let out = run(&p, "sarif", None);
    let notice = &invocation_notices(&out)[0]["locations"][0]["physicalLocation"];
    assert_eq!(
        notice["artifactLocation"],
        serde_json::json!({ "uri": "services/payments/pyproject.toml", "uriBaseId": "%SRCROOT%" }),
        "{out}"
    );
}

fn invocation_notices(sarif: &str) -> Vec<Value> {
    let sarif: Value = serde_json::from_str(sarif).unwrap();
    sarif["runs"][0]["invocations"][0]["toolConfigurationNotifications"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}
