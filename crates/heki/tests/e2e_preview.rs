//! `lint.preview` and `--preview` / `--no-preview`, and the stage `heki rule` gives each rule (end
//! to end, through the real binary). Which rules a preview rule's selection takes is tested on a
//! rule table with preview rules in `heki_rules::selection`.

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str = "[project]\nname = \"app\"\nversion = \"0\"\n";

/// A blocking call in a coroutine: `EFF101`, an error of a rule on by default.
const CODE: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

fn project(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &format!("{PYPROJECT}{lint}"));
    p.write("app.py", CODE);
    p
}

#[test]
fn preview_is_set_by_the_configuration_or_the_command_line_and_the_last_option_wins() {
    let p = project("preview_modes", "");
    let check = |args: &[&str]| {
        let mut all = vec!["check", "--no-cache"];
        all.extend_from_slice(args);
        p.heki(&all)
    };
    let plain = check(&[]);
    assert_eq!(plain.0, 1, "{plain:?}");
    assert!(plain.1.contains("EFF101"), "{plain:?}");
    // No rule is in preview, so preview changes no report; every spelling is accepted.
    for args in [
        &["--preview"][..],
        &["--no-preview"],
        &["--preview", "--no-preview"],
        &["--no-preview", "--preview"],
    ] {
        assert_eq!(check(args), plain, "{args:?}");
    }
    let prompt = |args: &[&str]| -> Value {
        let mut all = vec!["--generate-prompt", "--output-format", "json"];
        all.extend_from_slice(args);
        let (code, out, err) = check(&all);
        assert_eq!(code, 0, "{err}");
        let prompt: Value = serde_json::from_str(&out).unwrap();
        prompt["configuration"]["selection"]["preview"].clone()
    };
    assert_eq!(prompt(&[]), false);
    assert_eq!(prompt(&["--no-preview", "--preview"]), true);
    assert_eq!(prompt(&["--preview", "--no-preview"]), false);

    let configured = project("preview_configured", "\n[tool.heki.lint]\npreview = true\n");
    let configured_check = |args: &[&str]| {
        let mut all = vec!["check", "--no-cache"];
        all.extend_from_slice(args);
        configured.heki(&all)
    };
    assert_eq!(configured_check(&[]), plain);
    let (_, out, _) = configured_check(&["--generate-prompt", "--output-format", "json"]);
    let prompt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(prompt["configuration"]["selection"]["preview"], true);
    // The command line wins over the configuration.
    let (_, out, _) = configured_check(&[
        "--no-preview",
        "--generate-prompt",
        "--output-format",
        "json",
    ]);
    let prompt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(prompt["configuration"]["selection"]["preview"], false);
}

#[test]
fn lint_preview_takes_a_boolean() {
    let p = project(
        "preview_not_boolean",
        "\n[tool.heki.lint]\npreview = \"yes\"\n",
    );
    let (code, out, err) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("preview"), "{err}");
}

#[test]
fn every_rule_has_a_stage() {
    let p = Project::new("preview_stages");
    let (code, out, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    assert_eq!(code, 0);
    let rules: Vec<Value> = serde_json::from_str(&out).unwrap();
    // A rule the experimental registry lists is `experimental`, every other one `stable`: no
    // rule is in preview yet.
    for rule in &rules {
        let stage = if rule["experimental"].is_null() {
            "stable"
        } else {
            "experimental"
        };
        assert_eq!(rule["stage"], stage, "{}", rule["code"]);
    }
    assert!(rules.iter().any(|r| r["stage"] == "experimental"));
    let (_, out, _) = p.heki(&["rule", "EFF101", "--output-format", "json"]);
    let rule: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(rule["stage"], "stable");
}
