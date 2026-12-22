//! Experimental features as users see them: `heki rule`, and the documentation generator that
//! writes their page and checks the hand-written pages against them (end to end, through the
//! real binary).

mod common;

use common::{Project, python, repo_root};
use serde_json::{Value, json};
use std::process::Command;

const POLICY: &str = "Experimental features can still change in behavior or precision, or be \
    removed, in any release, and each change is listed in the release notes. An opt-in rule that is \
    not experimental is stable and runs when its code or name is selected.";

#[test]
fn rule_command_says_that_a_rule_is_experimental() {
    let p = Project::new("experimental_rule");
    let (code, doc, _) = p.heki(&["rule", "MUT112"]);
    assert_eq!(code, 0);
    let summary = "# conditional-ownership-mutation (MUT112)\n\nChanging in place a value \
        that is a new object on one path and borrowed state (a parameter, an attribute, a global, or \
        what a function returns of such state) on another.\n\n";
    let heuristic = "This rule is heuristic: a premise of its claim can be open (\"What a report \
        states\" lists them), so a report can be wrong about the code. It runs only when `select` \
        or `extend-select` names its code or name.\n\n";
    let note = "This rule is experimental. Its precision on real code bases is still low: much of \
        what it reports is code that changes a borrowed container on purpose.";
    assert!(
        doc.starts_with(&format!(
            "{summary}{heuristic}{note} {POLICY}\n\n## What it does\n"
        )),
        "{doc}"
    );
    let (_, other, _) = p.heki(&["rule", "MUT113"]);
    let note = "This rule is experimental. It has few reports, and most of them are still false.";
    assert!(
        other.contains(&format!(".\n\n{note} {POLICY}\n\n## What it does\n")),
        "{other}"
    );
    let (_, stable, _) = p.heki(&["rule", "MUT107"]);
    assert!(!stable.to_lowercase().contains("experimental"), "{stable}");

    let json = |rule: &str| -> Value {
        let (code, out, _) = p.heki(&["rule", rule, "--output-format", "json"]);
        assert_eq!(code, 0);
        serde_json::from_str(&out).unwrap()
    };
    let entry = &json("conditional-ownership-mutation")["experimental"];
    assert_eq!(
        (&entry["id"], &entry["kind"], &entry["since"]),
        (&json!("rule.MUT112"), &json!("rule"), &json!("0.2.0"))
    );
    assert_eq!(json("MUT107")["experimental"], Value::Null);
}

/// A copy of the generator and the hand-written pages it checks, so that the test can edit them.
struct DocsTree(Project);

impl DocsTree {
    fn new(name: &str) -> Self {
        let p = Project::new(name);
        let root = repo_root();
        for rel in [
            "scripts/build_docs.py",
            "scripts/ansi_svg.py",
            "scripts/generated_files.py",
            "scripts/set_release_versions.py",
            "Cargo.toml",
            "pyproject.toml",
            "zensical.toml",
            "README.md",
            "ARCHITECTURE.md",
            "CHANGELOG.md",
        ] {
            p.write(rel, &std::fs::read_to_string(root.join(rel)).unwrap());
        }
        for page in std::fs::read_dir(root.join("docs")).unwrap() {
            let path = page.unwrap().path();
            if path.extension().is_some_and(|e| e == "md") {
                let rel = format!("docs/{}", path.file_name().unwrap().to_str().unwrap());
                p.write(&rel, &std::fs::read_to_string(&path).unwrap());
            }
            // The home page links to the pages of the directories by their index.
            let index = path.join("index.md");
            if index.is_file() {
                let rel = format!(
                    "docs/{}/index.md",
                    path.file_name().unwrap().to_str().unwrap()
                );
                p.write(&rel, &std::fs::read_to_string(&index).unwrap());
            }
        }
        Self(p)
    }

    /// `build_docs.py [args]`: (exit code, stdout).
    fn build_docs(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(python())
            .arg("scripts/build_docs.py")
            .arg("--heki")
            .arg(common::heki_exe())
            .args(args)
            .current_dir(&self.0.dir)
            .output()
            .unwrap();
        let stdout = String::from_utf8(out.stdout).unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.is_empty(), "{stdout}{stderr}");
        (out.status.code().unwrap(), stdout)
    }

    /// Replaces `old` in `rel`, runs the check, and puts the page back.
    fn check_with(&self, rel: &str, old: &str, new: &str) -> (i32, String) {
        let original = self.0.read(rel);
        assert!(original.contains(old), "{rel}: no `{old}`");
        self.0.write(rel, &original.replacen(old, new, 1));
        let result = self.build_docs(&["--check"]);
        self.0.write(rel, &original);
        result
    }
}

#[test]
fn docs_check_fails_on_a_stale_experimental_page() {
    let docs = DocsTree::new("experimental_page");
    assert_eq!(docs.build_docs(&[]).0, 0);
    let page = docs.0.read("docs/experimental.md");
    assert!(
        page.contains(
            "| `rule.MUT112` | rule | [`MUT112`](rules/conditional-ownership-mutation.md) | \
             0.2.0 | - |"
        ),
        "{page}"
    );
    assert!(
        page.contains("| `command.inspect` | command | `heki inspect` | 0.2.1 | - |"),
        "{page}"
    );
    let index = docs.0.read("docs/rules/index.md");
    assert!(
        index.contains(&format!(
            " for.\n- \u{1f9ea} Experimental rule. {POLICY} See "
        )),
        "{index}"
    );
    let rule_page = docs.0.read("docs/rules/conditional-ownership-mutation.md");
    assert!(
        rule_page.contains("· Heuristic · Opt-in · Experimental · ")
            && rule_page.contains("!!! warning \"Experimental\"\n\n    Its precision"),
        "{rule_page}"
    );
    assert!(
        !docs
            .0
            .read("docs/rules/hash-attr-mutation.md")
            .contains("Experimental")
    );
    assert_eq!(docs.build_docs(&["--check"]).0, 0);

    let (code, out) = docs.check_with("docs/experimental.md", "0.2.0", "0.0.9");
    assert_eq!(code, 1);
    assert!(
        out.starts_with("Generated docs are out of date") && out.contains("experimental.md"),
        "{out}"
    );
}

#[test]
fn docs_check_fails_on_a_stale_example_image() {
    let docs = DocsTree::new("example_image");
    assert_eq!(docs.build_docs(&[]).0, 0);
    // The README's example as a terminal shows it: the rule code in bold red, the severity in
    // bold bright red.
    let image = docs.0.read("docs/assets/example-check.svg");
    assert!(
        image.contains(r#"class="b f1">EFF101</tspan>"#)
            && image.contains(r#"class="b f1">MUT119</tspan>"#)
            && image.matches(r#"class="b f9">error</tspan>"#).count() == 2
            && image.contains(r#"class="b f9">2 error(s)</tspan>"#)
            && image.contains("> in 3 file(s).</tspan>"),
        "{image}"
    );
    assert_eq!(docs.build_docs(&["--check"]).0, 0);

    // The image follows the code of the example.
    let (code, out) = docs.check_with("README.md", "async def greet(", "async def hello(");
    assert_eq!(code, 1);
    assert!(
        out.starts_with("Generated docs are out of date")
            && out.contains("docs/assets/example-check.svg"),
        "{out}"
    );
}

#[test]
fn docs_check_fails_where_a_page_marks_a_rule_differently_from_the_registry() {
    let docs = DocsTree::new("experimental_marks");
    assert_eq!(docs.build_docs(&[]).0, 0);
    let heading =
        "Experimental features are marked differently from the registry (edit them by hand):";

    // The row of an experimental rule says so.
    let (code, out) = docs.check_with(
        "docs/ownership.md",
        "the cause of the caught exception | heuristic, experimental, opt-in |",
        "the cause of the caught exception | heuristic, opt-in |",
    );
    assert_eq!(code, 1);
    assert!(
        out.starts_with(heading)
            && out.contains("docs/ownership.md:")
            && out.contains(": the row of MUT112 does not say experimental"),
        "{out}"
    );
    // The row of a stable rule does not, where the page names the rule in a link.
    let (code, out) = docs.check_with(
        "docs/effects.md",
        "| a loop whose every iteration sends a database statement |",
        "| an experimental loop over data whose every iteration sends a database statement |",
    );
    assert_eq!(code, 1);
    assert!(
        out.contains("docs/effects.md:") && out.contains(": the row of EFF103 says experimental"),
        "{out}"
    );
    // Also among other rules in its cell.
    let (code, out) = docs.check_with(
        "docs/ownership.md",
        "| [`MUT101`](rules/cached-property-stale-mutation.md) |",
        "| [`MUT101`](rules/cached-property-stale-mutation.md), \
         [`MUT111`](rules/cached-property-stale-read.md) |",
    );
    assert_eq!(code, 1);
    assert!(
        out.contains(": the row of MUT101, MUT111 does not say experimental"),
        "{out}"
    );
    // A rule named in the text of a cell is not the row's rule.
    let (code, out) = docs.check_with(
        "docs/adoption.md",
        "| [`EFF106`](rules/lock-or-tx-held-across-io.md) | heuristic |",
        "| [`EFF106`](rules/lock-or-tx-held-across-io.md) | heuristic; see `MUT112` |",
    );
    assert_eq!(code, 0, "{out}");

    // The changelog section of the release an entry names as `since` calls its target
    // experimental: a rule by its code, a command by its name.
    let (code, out) = docs.check_with(
        "CHANGELOG.md",
        "`MUT112` (`conditional-ownership-mutation`, opt-in, experimental)",
        "`MUT112` (`conditional-ownership-mutation`, opt-in)",
    );
    assert_eq!(code, 1);
    assert!(
        out.starts_with(heading)
            && out.contains("CHANGELOG.md: [0.2.0] does not call MUT112 experimental"),
        "{out}"
    );
    let (code, out) = docs.check_with(
        "CHANGELOG.md",
        "- `heki inspect <SYMBOL> [PATHS]...` (experimental) says",
        "- `heki inspect <SYMBOL> [PATHS]...` says",
    );
    assert_eq!(code, 1);
    assert!(
        out.contains("CHANGELOG.md: [0.2.1] does not call heki inspect experimental")
            && !out.contains("recommend"),
        "{out}"
    );
}

#[test]
fn docs_check_fails_where_a_page_marks_a_rule_heuristic_differently_from_the_rules() {
    let docs = DocsTree::new("heuristic_marks");
    assert_eq!(docs.build_docs(&[]).0, 0);
    let heading = "Heuristic rules are marked differently from the rules (edit them by hand):";
    let index = docs.0.read("docs/rules/index.md");
    assert!(
        index.contains("| OPT112 | [loop-linear-list-lookup](loop-linear-list-lookup.md) | ")
            && index.contains(" | ≈ 📜 |\n")
            && index.contains(" | ≈ 🔌 🧪 |\n"),
        "{index}"
    );
    let page = docs.0.read("docs/rules/loop-linear-list-lookup.md");
    assert!(
        page.contains("· Heuristic · Opt-in · ")
            && page.contains("!!! note \"Heuristic\"\n\n    This rule is heuristic: ")
            && page.contains("Of 50 sampled reports (round 5, 2026-12-04), 84% were right"),
        "{page}"
    );
    let contract = docs.0.read("docs/rules/write-owner-violation.md");
    assert!(
        contract.contains("· Heuristic · Contract · ")
            && contract.contains(
                "It runs when its contract is declared. Of 50 sampled reports (round 6, \
                 2026-12-17), 92% were right about the code."
            ),
        "{contract}"
    );
    let unmeasured = docs.0.read("docs/rules/readonly-return-mutation.md");
    assert!(
        unmeasured.contains("It runs when its contract is declared. It has not been measured yet."),
        "{unmeasured}"
    );

    // The row of a heuristic rule says so, in the guides and the measurements.
    for (rel, old, new, rule) in [
        (
            "docs/adoption.md",
            "| [`EFF106`](rules/lock-or-tx-held-across-io.md) | heuristic |",
            "| [`EFF106`](rules/lock-or-tx-held-across-io.md) | exact |",
            "EFF106",
        ),
        (
            "docs/precision.md",
            "| `OPT112` | heuristic | round 5",
            "| `OPT112` | exact | round 5",
            "OPT112",
        ),
    ] {
        let (code, out) = docs.check_with(rel, old, new);
        assert_eq!(code, 1, "{rel}");
        assert!(
            out.starts_with(heading)
                && out.contains(&format!("{rel}:"))
                && out.contains(&format!(": the row of {rule}"))
                && out.contains(" does not say heuristic"),
            "{rel}: {out}"
        );
    }
    // The row of an exact rule does not say heuristic.
    let (code, out) = docs.check_with(
        "docs/effects.md",
        "| a loop whose every iteration sends a database statement | exact, default |",
        "| a loop whose every iteration sends a database statement | heuristic, default |",
    );
    assert_eq!(code, 1);
    assert!(
        out.starts_with(heading)
            && out.contains("docs/effects.md:")
            && out.contains(": the row of EFF103 says heuristic"),
        "{out}"
    );
    // The measurements table is written from the data: a row edited by hand is stale.
    let (code, out) = docs.check_with(
        "docs/precision.md",
        "| 49 | 8 / 11 / 17 / 13 | 73% |",
        "| 49 | 8 / 11 / 18 / 12 | 76% |",
    );
    assert_eq!(code, 1);
    assert!(
        out.starts_with("Generated docs are out of date")
            && out.contains("docs/precision.md")
            && !out.contains("loop-unpooled-client.md"),
        "{out}"
    );
}

#[test]
fn the_precision_tables_and_rule_measurements_come_from_the_data() {
    let p = Project::new("precision_data");
    let (code, out, _) = p.heki(&["dump-precision"]);
    assert_eq!(code, 0);
    let published: Value = serde_json::from_str(&out).unwrap();
    let eff101 = &published["certifications"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["rule"] == "EFF101")
        .unwrap();
    assert_eq!(
        (&eff101["census"], &eff101["holdout"]),
        (
            &json!({"reports": 287, "false_claims": 0}),
            &json!({"reports": 152, "false_claims": 0})
        )
    );
    let (_, out, _) = p.heki(&["rule", "OPT112", "--output-format", "json"]);
    let rule: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        rule["measurement"],
        json!({
            "rule": "OPT112", "round": 5, "date": "2026-12-04", "sample": 50, "confirmed": 9,
            "plausible": 13, "benign": 20, "false_claims": 8, "right_percent": 84,
            "interval_percent": [71, 92], "real_harm_percent": 44
        })
    );
    assert_eq!(rule["certification"], Value::Null);
    let (_, out, _) = p.heki(&["rule", "MUT201", "--output-format", "json"]);
    let contract: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (&contract["measurement"], &contract["certification"]),
        (
            &json!({
                "rule": "MUT201", "round": 6, "date": "2026-12-17", "sample": 50, "confirmed": 0,
                "plausible": 20, "benign": 26, "false_claims": 4, "right_percent": 92,
                "interval_percent": [81, 97], "real_harm_percent": 40
            }),
            &Value::Null
        )
    );
    let (_, out, _) = p.heki(&["rule", "MUT202", "--output-format", "json"]);
    let unmeasured: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        (&unmeasured["measurement"], &unmeasured["certification"]),
        (&Value::Null, &Value::Null)
    );

    let docs = DocsTree::new("precision_page");
    assert_eq!(docs.build_docs(&[]).0, 0);
    let page = docs.0.read("docs/precision.md");
    assert!(
        page.contains("| `EFF101` | 0.2.0 | 287 / 0 | 152 / 0 | - |\n")
            && page.contains(
                "| `OPT112` | heuristic | round 5, 2026-12-04 | 50 | 9 / 13 / 20 / 8 | 84% | \
                 71-92% | 44% |\n"
            ),
        "{page}"
    );
    // A page whose markers are gone cannot be written.
    let original = docs.0.read("docs/precision.md");
    let unmarked = original.replace("<!-- End of the generated measurements. -->", "");
    docs.0.write("docs/precision.md", &unmarked);
    let out = Command::new(python())
        .args(["scripts/build_docs.py", "--check", "--heki"])
        .arg(common::heki_exe())
        .current_dir(&docs.0.dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr).trim_end(),
        "docs/precision.md: no generated part named measurements"
    );
}

#[test]
fn docs_check_fails_on_a_stale_recommend_example_or_schema() {
    let docs = DocsTree::new("recommend_page");
    assert_eq!(docs.build_docs(&[]).0, 0);
    let page = docs.0.read("docs/recommend.md");
    assert!(
        page.contains("```console\n$ heki recommend app\nheki recommend (experimental) on .: ")
            && page.contains("were not analyzed (tests/test_users.py)"),
        "{page}"
    );
    let schema: Value =
        serde_json::from_str(&docs.0.read("docs/schemas/recommend-3.json")).unwrap();
    assert_eq!(
        schema["$id"],
        json!("https://heki.koxudaxi.dev/schemas/recommend-3.json")
    );
    assert_eq!(docs.build_docs(&["--check"]).0, 0);

    // The report follows the example's files.
    let (code, out) = docs.check_with(
        "docs/recommend.md",
        "# tests/test_users.py",
        "# app/test_users.py",
    );
    assert_eq!(code, 1);
    assert!(
        out.starts_with("Generated docs are out of date") && out.contains("docs/recommend.md"),
        "{out}"
    );
    let (code, out) = docs.check_with(
        "docs/schemas/recommend-3.json",
        "\"title\": \"heki recommend\"",
        "\"title\": \"x\"",
    );
    assert_eq!(code, 1);
    assert!(out.contains("docs/schemas/recommend-3.json"), "{out}");
}
