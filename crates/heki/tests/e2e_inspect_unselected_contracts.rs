//! `heki inspect` shows the roles a function has in every declared contract, whatever rules the
//! run runs, end to end through the real binary: it compiles the scopes of an effect
//! boundary whose rule the run leaves out, so an entry written wrong there is an error of the
//! command, as it is of `heki check` when the rule runs.

mod common;

use common::Project;
use serde_json::{Value, json};

fn project(name: &str, scope: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"shop\"\n\n[[tool.heki.effect-boundaries]]\nname = \"pure-views\"\n\
             scopes = [\"{scope}\"]\nforbid = [\"reads-environment\"]\n"
        ),
    )
    .write("shop/__init__.py", "")
    .write(
        "shop/render.py",
        "import os\n\n\ndef render(name: str) -> str:\n    return name.title()\n\n\n\
         def debug() -> bool:\n    return os.environ.get(\"DEBUG\") == \"1\"\n",
    );
    p
}

/// `debug` reads the environment, which the boundary forbids. `--ignore EFF201` leaves the
/// boundary's rule out of the run, and selecting another rule alone does not: `debug` is a scope
/// of the boundary either way, and only a run of the rule reports it, which makes it `reported`.
#[test]
fn a_boundary_whose_rule_does_not_run_has_its_roles() {
    let p = project("inspect_unselected_roles", "shop.{render,views}");
    for (option, rule, roles, rules) in [
        ("--ignore", "EFF201", json!(["boundary-scope"]), json!([])),
        (
            "--select",
            "MUT110",
            json!(["boundary-scope", "reported"]),
            json!(["EFF201"]),
        ),
    ] {
        let args = [
            "inspect",
            "shop.render.debug",
            option,
            rule,
            "--output-format",
            "json",
        ];
        let (code, stdout, stderr) = p.heki(&args);
        assert_eq!(code, 0, "{stderr}");
        let report: Value = serde_json::from_str(&stdout).unwrap();
        let expected = json!([{"kind": "effect-boundaries", "name": "pure-views", "roles": roles}]);
        assert_eq!(report["contracts"], expected, "{option}");
        let reported: Vec<&Value> = (report["reports"].as_array().unwrap().iter())
            .map(|r| &r["rule_code"])
            .collect();
        assert_eq!(json!(reported), rules, "{option}");
    }
}

/// The same scope with its alternation left open, while `EFF201` is ignored.
#[test]
fn a_scope_written_wrong_is_an_error_whatever_the_selection() {
    let p = project("inspect_unselected_bad_scope", "shop.{render,views");
    let error = "error: pyproject.toml:6:11: invalid glob `shop.{render,views` in \
                 effect-boundaries.scopes: error parsing glob 'shop.{render,views': unclosed \
                 alternate group; missing '}'";
    let (code, stdout, stderr) = p.heki(&["inspect", "shop.render.debug", "--ignore", "EFF201"]);
    assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
    assert!(stderr.contains(error), "{stderr}");
    let (code, stdout, stderr) = p.heki(&["check", "--select", "EFF201"]);
    assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
    assert!(stderr.starts_with(error), "{stderr}");
}
