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
