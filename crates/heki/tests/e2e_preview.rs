//! What replaced the preview stage (end to end, through the real binary): `lint.preview`,
//! `--preview` and `--no-preview` are removed, the rule JSON has no `stage`, and `heki check`
//! warns about `ALL` and a prefix that selects no default rule in `select` / `extend-select`.

mod common;

use common::Project;
use serde_json::Value;

const PYPROJECT: &str = "[project]\nname = \"app\"\nversion = \"0\"\n";

/// A blocking call in a coroutine: `EFF101`, an error of a default rule.
const CODE: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

fn project(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &format!("{PYPROJECT}{lint}"));
    p.write("app.py", CODE);
    p
}

#[test]
fn the_preview_options_and_key_are_removed() {
    let p = project("preview_removed", "");
    for args in [
        &["check", "--preview"][..],
        &["check", "--no-preview"],
        &["server", "--preview"],
    ] {
        let (code, _, stderr) = p.heki(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains("unexpected argument"), "{args:?}: {stderr}");
    }
    let configured = project("preview_key", "\n[tool.heki.lint]\npreview = true\n");
    let (code, out, err) = configured.heki(&["check", "--no-cache"]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("`preview` is removed"), "{err}");
    // The prompt's selection has no `preview` field any more.
    let (code, out, err) = p.heki(&[
        "check",
        "--no-cache",
        "--generate-prompt",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 0, "{err}");
    let prompt: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(prompt["version"], 2);
    let selection = &prompt["configuration"]["selection"];
    assert!(selection.get("preview").is_none(), "{selection}");
    assert!(prompt.get("heuristic_rules_off").is_none(), "{prompt}");
}

#[test]
fn no_rule_has_a_stage() {
    let p = Project::new("preview_stages");
    let (code, out, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    assert_eq!(code, 0);
    let rules: Vec<Value> = serde_json::from_str(&out).unwrap();
    for rule in &rules {
        assert!(rule.get("stage").is_none(), "{}", rule["code"]);
        let activation = rule["activation"].as_str().unwrap();
        assert!(
            ["default", "opt-in", "contract"].contains(&activation),
            "{}",
            rule["code"]
        );
        // A default rule is exact.
        assert!(
            activation != "default" || rule["certainty"] == "exact",
            "{}",
            rule["code"]
        );
    }
}

#[test]
fn all_and_a_prefix_that_selects_no_default_rule_warn() {
    let p = project("select_hint", "");
    let check = |args: &[&str]| {
        let mut all = vec!["check", "--no-cache"];
        all.extend_from_slice(args);
        p.heki(&all)
    };
    let plain = check(&[]);
    // `ALL` selects what no `select` selects, and says so.
    let (code, out, err) = check(&["--select", "ALL"]);
    assert_eq!((code, &out), (plain.0, &plain.1), "{err}");
    assert!(
        err.contains(
            "warning: Selection `ALL` selects the default rules, as no `select` does. Name an \
             opt-in rule by its code or name to run it (`heki rule --all` lists them)"
        ),
        "{err}"
    );
    // `IMP` matches opt-in and contract rules only.
    let (code, out, err) = check(&["--select", "IMP"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        err.contains(
            "warning: Selection `IMP` selects no default rule: `IMP` and other prefixes select \
             only the default rules and the contract rules."
        ),
        "{err}"
    );
    // A prefix that selects a default rule, and a code, do not warn.
    for args in [&["--select", "EFF"][..], &["--extend-select", "IMP101"]] {
        let (_, _, err) = check(args);
        assert!(!err.contains("warning: Selection"), "{args:?}: {err}");
    }
}
