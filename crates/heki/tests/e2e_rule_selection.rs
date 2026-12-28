//! Rule selection as Ruff users expect it: an empty `select` and `per-file-ignores` globs (end
//! to end, through the real binary).

mod common;

use common::Project;

const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// A wait whose length the caller passes, which may be zero: a heuristic `EFF101` report.
const POSSIBLY_BLOCKING: &str =
    "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)\n";

fn concise(p: &Project, args: &[&str]) -> Vec<String> {
    let mut all = vec!["--output-format", "concise"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    stdout.lines().map(str::to_owned).collect()
}

#[test]
fn an_empty_select_starts_from_no_rules() {
    let p = Project::new("empty_select");
    p.write("app.py", BLOCKING).write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = []\nextend-select = [\"MUT106\"]\n",
    );
    assert_eq!(concise(&p, &[]), Vec::<String>::new());
    // Without the key, the default rules run.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT106\"]\n",
    );
    let out = concise(&p, &[]);
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("app.py:5:5: EFF101"), "{out:?}");
    // `--select` on the command line wins over an empty configured `select`.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = []\n",
    );
    assert_eq!(concise(&p, &["--select", "EFF101"]).len(), 1);
}

#[test]
fn per_file_ignores_globs_match_across_directories_as_in_ruff() {
    let p = Project::new("per_file_globs");
    p.write("scripts/top.py", BLOCKING)
        .write("scripts/tools/worker.py", BLOCKING)
        .write("src/app.py", BLOCKING)
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nper-file-ignores = { \"scripts/*.py\" = [\"EFF101\"] }\n",
        );
    let out = concise(&p, &[]);
    assert_eq!(out.len(), 1, "{out:?}");
    assert!(out[0].starts_with("src/app.py:5:5: EFF101"), "{out:?}");
}

#[test]
fn a_per_file_ignores_key_with_a_bang_ignores_the_rules_in_every_other_file_as_in_ruff() {
    let p = Project::new("per_file_negated");
    p.write("pkg/strict/m.py", BLOCKING)
        .write("pkg/loose/m.py", BLOCKING)
        .write("top.py", BLOCKING);
    let reported = |keys: &str| -> Vec<String> {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\nper-file-ignores = {{ {keys} }}\n"
            ),
        );
        let files = concise(&p, &[]).into_iter();
        files
            .filter_map(|line| line.split_once(':').map(|(file, _)| file.to_owned()))
            .collect()
    };
    let ignore = r#"["EFF101"]"#;
    // Only `pkg/strict` keeps the rule.
    assert_eq!(
        reported(&format!(r#""!pkg/strict/**" = {ignore}"#)),
        ["pkg/strict/m.py"]
    );
    // The negated glob is the whole pattern after the bang, groups included.
    assert_eq!(
        reported(&format!(r#""!pkg/{{strict/,loose/}}m.py" = {ignore}"#)),
        ["pkg/loose/m.py", "pkg/strict/m.py"]
    );
    assert_eq!(
        reported(&format!(r#""!{{pkg/strict/,}}top.py" = {ignore}"#)),
        ["top.py"]
    );
    // Only the first bang negates: `!!top.py` ignores every file but `!top.py`.
    assert_eq!(
        reported(&format!(r#""!!top.py" = {ignore}"#)),
        Vec::<String>::new()
    );
    // The ignored files of two keys add up, a negated key beside a plain one.
    assert_eq!(
        reported(&format!(
            r#""!pkg/**" = {ignore}, "pkg/loose/**" = {ignore}"#
        )),
        ["pkg/strict/m.py"]
    );
    assert_eq!(
        reported(&format!(
            r#""!pkg/strict/**" = {ignore}, "!pkg/loose/**" = {ignore}"#
        )),
        Vec::<String>::new()
    );
}

/// A project with a heuristic report of an exact rule (`EFF101`) and a contract rule's report
/// (`MUT201`).
fn heuristic_and_contract(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write("app.py", POSSIBLY_BLOCKING)
        .write(
            "models.py",
            "class Model:\n    def __init__(self):\n        self.fields = []\n\n\ndef add(m: Model):\n    m.fields.append(1)\n",
        )
        .write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}\n[[tool.heki.write-owners]]\nname = \"store\"\ntargets = [\"models.Model.fields\"]\nallowed-writers = [\"store.*\"]\n"
            ),
        );
    p
}

/// `heki check <args>` as the user types it (without the `--heuristic` of `Project::check`):
/// `(exit code, codes reported with their tier, stderr)`.
fn plain(p: &Project, args: &[&str]) -> (i32, Vec<String>, String) {
    let all = [&["check", "--output-format", "json"][..], args].concat();
    let (code, stdout, stderr) = p.heki(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
    let codes = diags
        .iter()
        .map(|d| common::tiered_code(d).to_owned())
        .collect();
    (code, codes, stderr)
}

#[test]
fn heuristic_reports_show_when_named_or_with_lint_heuristic_and_contract_rules_when_declared() {
    let p = heuristic_and_contract("heuristic_selection", "");
    // The default set is the exact rules, which show their exact reports only, and the contract
    // rules.
    assert_eq!(plain(&p, &[]).1, ["MUT201"]);
    // A prefix or `ALL` shows no heuristic report without `lint.heuristic`, except those of the
    // contract rules, which run whatever `select` names.
    assert_eq!(plain(&p, &["--select", "EFF"]).1, ["MUT201"]);
    assert_eq!(plain(&p, &["--select", "ALL"]).1, ["MUT201"]);
    // An exact code or name shows them.
    for by_name in [
        ["--select", "EFF101"],
        ["--extend-select", "async-blocking-call"],
    ] {
        assert_eq!(plain(&p, &by_name).1, ["EFF101 [heuristic]", "MUT201"]);
    }
    // `--heuristic` shows them, by default and for prefixes.
    assert_eq!(
        plain(&p, &["--heuristic"]).1,
        ["EFF101 [heuristic]", "MUT201"]
    );
    assert_eq!(
        plain(&p, &["--heuristic", "--select", "EFF"]).1,
        ["EFF101 [heuristic]", "MUT201"]
    );
    // The last of `--heuristic` / `--no-heuristic` wins.
    assert_eq!(plain(&p, &["--heuristic", "--no-heuristic"]).1, ["MUT201"]);

    // The configuration key, which the command line overrides both ways.
    let p = heuristic_and_contract("heuristic_key", "heuristic = true\n");
    assert_eq!(plain(&p, &[]).1, ["EFF101 [heuristic]", "MUT201"]);
    assert_eq!(plain(&p, &["--no-heuristic"]).1, ["MUT201"]);
    let p = heuristic_and_contract("heuristic_key_off", "heuristic = false\n");
    assert_eq!(
        plain(&p, &["--heuristic"]).1,
        ["EFF101 [heuristic]", "MUT201"]
    );
    let p = heuristic_and_contract("heuristic_key_typed", "heuristic = \"yes\"\n");
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("heuristic"), "{stderr}");
}

/// `EFF111` and `EFF113`, the codes of the heuristic tiers of `EFF101` and `EFF103` before
/// 0.4.0, name no rule (no code is an alias of another): a selector, a suppression, and a
/// baseline entry with one are read like any unknown code.
#[test]
fn the_former_codes_of_the_heuristic_tiers_name_no_rule() {
    let p = Project::new("former_heuristic_codes");
    p.write("app.py", POSSIBLY_BLOCKING);
    for selector in [
        "EFF111",
        "EFF113",
        "async-possibly-blocking-call",
        "loop-possible-db-query",
    ] {
        let (code, _, stderr) = p.heki(&["check", "--select", selector]);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains(&format!("unknown rule selector `{selector}` in `--select`")),
            "{stderr}"
        );
    }
    // A suppression with a former code suppresses nothing.
    p.write(
        "app.py",
        &POSSIBLY_BLOCKING.replace(
            "time.sleep(delay)",
            "time.sleep(delay)  # heki: ignore[EFF111]",
        ),
    );
    assert_eq!(plain(&p, &["--heuristic"]).1, ["EFF101 [heuristic]"]);
    // A baseline entry with a former code allows nothing: the report is a regression, and the
    // entry can only be removed by recording the baseline again.
    p.write("app.py", POSSIBLY_BLOCKING);
    let (code, _, stderr) = p.check(&["--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    assert!(recorded.contains("rule_code = \"EFF101\""), "{recorded}");
    p.write("b.toml", &recorded.replace("EFF101", "EFF111"));
    let (code, _, stderr) = p.check(&["--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("Found 1 Ratchet regression(s)")
            && stderr.contains("EFF111 `time.sleep` can shrink 1 -> 0"),
        "{stderr}"
    );
}

/// A project nobody has set heki up in (no heki configuration): a heuristic `EFF101` report,
/// which a run withholds, and an exact `MUT110` report (a `Sequence` parameter handed to a
/// helper that appends to a list), a warning.
fn unconfigured_with_heuristic(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app.py", POSSIBLY_BLOCKING).write(
        "fill.py",
        "from collections.abc import Sequence\n\n\ndef add_one(values):\n    \
         if isinstance(values, list):\n        values.append(1)\n\n\n\
         def fill(values: Sequence[int]) -> None:\n    add_one(values)\n",
    );
    p
}

#[test]
fn a_text_run_says_how_many_heuristic_reports_it_left_off() {
    let p = unconfigured_with_heuristic("heuristic_hint");
    // The heuristic `EFF101` report is withheld: one line counts it, and names the option that
    // lists it as a description, not as a command a first run would take for its next step.
    let note = "Not shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).\n";
    // The full output then names the pages of the reported rules.
    for (format, after) in [
        (
            "full",
            "\nMUT110  readonly-param-mutation  heki rule MUT110  https://heki.koxudaxi.dev/rules/readonly-param-mutation/\n",
        ),
        ("concise", ""),
    ] {
        // The `MUT110` report is a warning, and the run passes.
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", format]);
        assert_eq!(code, 0, "{stdout}{stderr}");
        let tail = format!("{note}{after}");
        assert!(stderr.ends_with(&tail), "{format}: {stderr}");
    }
    // A run that selects rules and shows nothing also points to `heki recommend`.
    let next = format!(
        "{note}Next: `heki recommend` lists the rules worth turning on here and the parameter \
         types the code already keeps.\n"
    );
    for args in [
        &["--select", "EFF"][..],
        &["--select", "EFF", "--ignore", "EFF117,EFF118"],
    ] {
        let (_, _, stderr) = p.heki(&[&["check"][..], args].concat());
        assert!(stderr.ends_with(&next), "{args:?}: {stderr}");
    }
    // Nothing withheld, nothing said: also when opt-in rules are off.
    for args in [
        &["--heuristic"][..],
        &["--select", "EFF101"],
        &["--select", "MUT110"],
        &["--ignore", "EFF101"],
    ] {
        let (_, _, stderr) = p.heki(&[&["check"][..], args].concat());
        assert!(!stderr.contains("Not shown:"), "{args:?}: {stderr}");
    }
    // Machine-readable formats print no note.
    for format in ["json", "github", "sarif"] {
        let (_, _, stderr) = p.heki(&["check", "--output-format", format]);
        assert!(!stderr.contains("heuristic"), "{format}: {stderr}");
    }
    // A run with a baseline counts the withheld reports the baseline does not allow.
    let baseline = ["check", "--baseline", "b.toml"];
    let (code, _, stderr) = p.heki(&[&baseline[..], &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = p.heki(&baseline);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.ends_with(note), "{stderr}");
    std::fs::remove_file(p.dir.join("b.toml")).unwrap();
    let (code, _, stderr) =
        p.heki(&[&baseline[..], &["--heuristic", "--update-baseline"]].concat());
    assert_eq!(code, 0, "{stderr}");
    p.write("more.py", POSSIBLY_BLOCKING);
    let (code, _, stderr) = p.heki(&baseline);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.ends_with(note), "{stderr}");
    std::fs::remove_file(p.dir.join("more.py")).unwrap();
    let (_, _, stderr) = p.heki(&baseline);
    assert!(!stderr.contains("Not shown:"), "{stderr}");
}

/// A heki configuration keeps the line, as it does not say that it wants the reports left out:
/// `lint.heuristic` says it, in any configuration file and on the command line.
#[test]
fn a_set_heuristic_option_ends_the_count_of_a_configured_project() {
    let note = "Not shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).\n";
    let runs = |p: &Project, runs: &[(&[&str], bool)]| {
        for (args, told) in runs {
            let (_, _, stderr) = p.heki(&[&["check"][..], args].concat());
            assert_eq!(stderr.contains(note), *told, "{args:?}: {stderr}");
            assert_eq!(stderr.contains("Not shown:"), *told, "{args:?}: {stderr}");
            assert!(!stderr.contains("Next:"), "{args:?}: {stderr}");
        }
    };
    let unset = heuristic_and_contract("heuristic_hint_configured", "");
    runs(
        &unset,
        &[
            (&[], true),
            (&["--output-format", "concise"], true),
            (&["--output-format", "json"], false),
            (&["--output-format", "github"], false),
            (&["--select", "ALL"], true),
            (&["--extend-select", "OPT"], true),
            (&["--extend-select", "EFF101"], false),
            (&["--no-heuristic"], false),
            (&["--no-heuristic", "--select", "ALL"], false),
            (&["--heuristic"], false),
        ],
    );
    let off = heuristic_and_contract("heuristic_hint_off", "heuristic = false\n");
    runs(
        &off,
        &[
            (&[], false),
            (&["--select", "ALL"], false),
            (&["--heuristic"], false),
        ],
    );
    let on = heuristic_and_contract("heuristic_hint_on", "heuristic = true\n");
    runs(&on, &[(&[], false), (&["--no-heuristic"], false)]);
    // A `heki.toml`, whose contracts are in a file it includes.
    let p = Project::new("heuristic_hint_heki_toml");
    p.write("app.py", POSSIBLY_BLOCKING).write(
        "walls.toml",
        "[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"app\"]\nforbid = [\"db\"]\n",
    );
    let include = "include = [\"walls.toml\"]\n";
    p.write("heki.toml", include);
    runs(&p, &[(&[], true)]);
    p.write(
        "heki.toml",
        &format!("{include}\n[lint]\nheuristic = false\n"),
    );
    runs(&p, &[(&[], false)]);
    // A project nobody has configured: the option of the command line counts there too.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let (_, _, stderr) = p.heki(&["check"]);
    assert!(stderr.contains(note), "{stderr}");
    let (_, _, stderr) = p.heki(&["check", "--no-heuristic"]);
    assert!(!stderr.contains("Not shown:"), "{stderr}");
}

#[test]
fn every_output_labels_a_heuristic_report_and_only_that() {
    let p = heuristic_and_contract("heuristic_labels", "heuristic = true\n");
    let (_, full, _) = p.heki(&["check"]);
    assert!(
        full.contains("app.py:5:5: EFF101 (async-blocking-call) [warning, heuristic] `handler`"),
        "{full}"
    );
    assert!(
        full.contains("MUT201 (write-owner-violation) [error, heuristic] "),
        "{full}"
    );
    let (_, concise, _) = p.heki(&["check", "--output-format", "concise"]);
    assert!(
        concise.starts_with("app.py:5:5: EFF101 [warning, heuristic] `handler`"),
        "{concise}"
    );
    let (_, github, _) = p.heki(&["check", "--output-format", "github"]);
    assert!(
        github.contains(",title=heki EFF101 (heuristic)::"),
        "{github}"
    );
    let (_, json, _) = p.heki(&["check", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert!(
        diags.iter().all(|d| d["certainty"] == "heuristic"),
        "{json}"
    );
    let (_, sarif, _) = p.heki(&["check", "--output-format", "sarif"]);
    let sarif: serde_json::Value = serde_json::from_str(&sarif).unwrap();
    for rule in sarif["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap()
    {
        assert_eq!(
            rule["properties"],
            serde_json::json!({ "precision": "medium", "tags": ["heuristic"] }),
            "{rule}"
        );
    }
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{sarif}");
    for result in results {
        assert_eq!(
            result["properties"]["tags"],
            serde_json::json!(["heuristic"]),
            "{result}"
        );
    }
}

#[test]
fn an_exact_report_runs_by_default_and_carries_no_label() {
    let p = Project::new("exact_labels");
    p.write("app.py", BLOCKING)
        .write("pyproject.toml", "[project]\nname = \"t\"\n");
    assert_eq!(plain(&p, &[]).1, ["EFF101"]);
    let (_, full, _) = p.heki(&["check"]);
    assert!(
        full.starts_with("app.py:5:5: EFF101 (async-blocking-call) [error] `handler`"),
        "{full}"
    );
    let (_, github, _) = p.heki(&["check", "--output-format", "github"]);
    assert!(github.contains(",title=heki EFF101::"), "{github}");
    let (_, json, _) = p.heki(&["check", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    assert_eq!(diags[0]["certainty"], "exact", "{json}");
    let (_, sarif, _) = p.heki(&["check", "--output-format", "sarif"]);
    let sarif: serde_json::Value = serde_json::from_str(&sarif).unwrap();
    assert_eq!(
        sarif["runs"][0]["tool"]["driver"]["rules"][0]["properties"],
        serde_json::json!({ "precision": "very-high" }),
        "{sarif}"
    );
}

/// One `OPT101` report whose rewrite is proven safe, and one whose rewrite a call to unknown
/// code blocks.
const PROVEN_AND_BLOCKED: &str = "\
def proven(items):
    rows = []
    for item in items:
        rows = rows + [item]
    return rows


def blocked(items, sink):
    rows = []
    for item in items:
        rows = rows + [item]
        sink(rows)
    return rows
";

#[test]
fn an_opt_report_has_its_rules_certainty_only_when_its_rewrite_is_proven() {
    let p = Project::new("opt_report_tier");
    p.write("app.py", PROVEN_AND_BLOCKED);
    let (code, rule, _) = p.heki(&["rule", "OPT101", "--output-format", "json"]);
    assert_eq!(code, 0);
    let rule: serde_json::Value = serde_json::from_str(&rule).unwrap();
    let (_, json, stderr) = p.heki(&["check", "--select", "OPT101", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let tiers: Vec<(&serde_json::Value, &serde_json::Value)> = diags
        .iter()
        .map(|d| (&d["line"], &d["certainty"]))
        .collect();
    assert_eq!(
        tiers,
        [
            (&serde_json::json!(4), &rule["certainty"]),
            (&serde_json::json!(11), &serde_json::json!("heuristic")),
        ],
        "{json}{stderr}"
    );
    // The message states what the statement does each time it runs, and no size or cost.
    for d in &diags {
        assert_eq!(
            d["message"],
            "`rows = rows + [...]` copies the whole list each time it runs in the loop"
        );
    }
}

/// Three `OPT110` scans whose rewrite is proven safe: in a loop over an input, in a loop the
/// code fixes at 50 trips, and in one it fixes at 5.
const TRIPS: &str = "\
def data_sized(probes, n):
    known = list(range(n))
    hits = 0
    for p in probes:
        if int(p) in known:
            hits += 1
    return hits


def fixed_past_small(n):
    known = list(range(n))
    hits = 0
    for p in range(50):
        if p in known:
            hits += 1
    return hits


def fixed_small(n):
    known = list(range(n))
    hits = 0
    for p in range(5):
        if p in known:
            hits += 1
    return hits
";

#[test]
fn a_proven_opt_report_in_a_loop_the_code_fixes_is_never_exact() {
    let p = Project::new("opt_report_trips");
    p.write("app.py", TRIPS);
    let (_, rule, _) = p.heki(&["rule", "OPT110", "--output-format", "json"]);
    let rule: serde_json::Value = serde_json::from_str(&rule).unwrap();
    let (_, json, stderr) = p.heki(&["check", "--select", "OPT110", "--output-format", "json"]);
    let diags: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let tiers: Vec<(&serde_json::Value, &serde_json::Value)> = diags
        .iter()
        .map(|d| (&d["line"], &d["certainty"]))
        .collect();
    // Fixed at 50, the scan is still reported, but as heuristic: the report would be true, and
    // a fixed count is no evidence of harm either way. Fixed at 5, it is not reported.
    assert_eq!(
        tiers,
        [
            (&serde_json::json!(5), &rule["certainty"]),
            (&serde_json::json!(14), &serde_json::json!("heuristic")),
        ],
        "{json}{stderr}"
    );
    assert!(
        diags.iter().all(|d| d["help"]
            .as_str()
            .unwrap()
            .contains("[proven-safe suggestion")),
        "{json}"
    );
}

/// A tuple grown on every iteration of a loop over an input: an exact `OPT103` report.
const TUPLE_GROWTH: &str = "\
def collect(items):
    out = ()
    for item in items:
        out = out + (item,)
    return out
";

#[test]
fn the_size_dependent_rewrites_are_opt_in_and_fix_applies_them_once_selected() {
    let p = Project::new("size_dependent_opt_in");
    p.write("app.py", TRIPS).write("acc.py", TUPLE_GROWTH);
    let lines = |args: &[&str]| -> Vec<(String, u64)> {
        let all = [&["check", "--output-format", "json"][..], args].concat();
        let (code, stdout, stderr) = p.heki(&all);
        assert!(code == 0 || code == 1, "{stdout}{stderr}");
        let diags: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        diags
            .iter()
            .map(|d| {
                let code = d["rule_code"].as_str().unwrap().to_owned();
                (code, d["line"].as_u64().unwrap())
            })
            .collect()
    };
    // A run without a selection leaves them off, with `--heuristic` too.
    for args in [&[][..], &["--heuristic"]] {
        assert_eq!(lines(args), [], "{args:?}");
    }
    // A prefix selects them with their exact reports, their codes with the heuristic ones too.
    let named = [("OPT103".to_owned(), 4), ("OPT110".to_owned(), 5)];
    assert_eq!(lines(&["--select", "OPT"]), named);
    assert_eq!(
        lines(&["--extend-select", "OPT103,OPT110"]),
        [
            named[0].clone(),
            named[1].clone(),
            ("OPT110".to_owned(), 14)
        ]
    );
    // Selecting a rule with a rewrite is what lets `--diff` and `--fix` apply it to the reports
    // the run shows: by its code also over the loop the code fixes at 50 trips. `ignore` still
    // removes it.
    for (selector, fixes) in [("OPT", 1), ("OPT110", 2)] {
        let (code, _, stderr) = p.heki(&["check", "--diff", "--extend-select", selector]);
        assert_eq!(code, 1, "{stderr}");
        assert!(
            stderr.contains(&format!("Would fix {fixes} issue(s) in 1 file(s).")),
            "{selector}: {stderr}"
        );
    }
    let ignored = ["--extend-select", "OPT110", "--ignore", "OPT110"];
    assert_eq!(lines(&ignored), []);
    for args in [&[][..], &ignored] {
        let (code, stdout, stderr) = p.heki(&[&["check", "--diff"][..], args].concat());
        assert_eq!((code, stdout.as_str()), (0, ""), "{args:?}: {stderr}");
    }
}

#[test]
fn the_first_run_line_names_all_and_a_selecting_run_does_not() {
    let families = "for changes to objects other code holds, blocking calls and other side \
                    effects, slow pandas and NumPy building, slow code in loops, and imports";
    let checked = format!("Checked 2 file(s) (3 function(s)) with 12 rule(s) {families}");
    let hint = "Next: `heki check --select ALL` also runs the opt-in rules. `heki recommend` \
                lists the ones worth turning on here and the parameter types the code already \
                keeps.\n";
    let p = Project::new("recommend_hint");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/util.py", "def add(a, b):\n    return a + b\n");
    let stderr = |args: &[&str]| {
        let (code, _, stderr) = p.heki(&[&["check"][..], args].concat());
        assert!(code == 0 || code == 1, "{stderr}");
        stderr
    };
    // A clean run says what it checked and what to do next, in both text formats.
    for args in [&[][..], &["--output-format", "concise"], &["app"]] {
        let out = stderr(args);
        assert_eq!(out, format!("{checked}: no reports.\n{hint}"), "{args:?}");
    }
    // A run that selects rules, by a prefix or a code, is past that step.
    let recommend = "\nNext: `heki recommend` lists the rules worth turning on here and the \
                     parameter types the code already keeps.\n";
    for args in [&["--select", "ALL"], &["--extend-select", "OPT103"]] {
        let out = stderr(args);
        assert!(out.ends_with(recommend), "{args:?}: {out}");
    }
    // Not in the other formats, not for a file or the files of `--touched`, and not with a
    // baseline.
    let none: [&[&str]; 6] = [
        &["--output-format", "json"],
        &["--output-format", "github"],
        &["--output-format", "sarif"],
        &["app/util.py"],
        &[".", "--touched", "app/util.py"],
        &["--baseline", "b.toml"],
    ];
    p.write("b.toml", "version = 2\n");
    for args in none {
        assert!(!stderr(args).contains("Next:"), "{args:?}");
    }
    // A run that checked part of the project says no "Checked": it did not pass as a whole run.
    // The baseline run passes and says it.
    assert!(!stderr(&["app/util.py"]).contains("Checked "));
    assert!(stderr(&["--baseline", "b.toml"]).contains(&checked));
    // Not when the run shows a report.
    p.write("app/api.py", BLOCKING);
    let out = stderr(&[]);
    assert!(!out.contains("Next:") && !out.contains("Checked "), "{out}");
    std::fs::remove_file(p.dir.join("app/api.py")).unwrap();
    // Not once heki is set up in the project: a `[tool.heki]` table or a `heki.toml`, also one
    // that holds only `target-version`, as `heki init` writes it on a project with no report and
    // no contract to enable. A heuristic report withheld there is still counted.
    p.write("app/wait.py", POSSIBLY_BLOCKING);
    let note = "Not shown: 1 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).\n";
    assert!(stderr(&[]).contains(&format!("\n{note}Next:")));
    let only_target = "target-version = \"py312\"\n";
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n[tool.heki]\n{only_target}"),
    );
    let checked_wait = format!("Checked 3 file(s) (5 function(s)) with 12 rule(s) {families}");
    assert_eq!(stderr(&[]), format!("{checked_wait}: no reports.\n{note}"));
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("heki.toml", only_target);
    assert_eq!(stderr(&[]), format!("{checked_wait}: no reports.\n{note}"));
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    std::fs::remove_file(p.dir.join("app/wait.py")).unwrap();
    // Not once a contract is declared.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"app.util\"]\nforbid = [\"blocking\"]\n",
    );
    assert_eq!(
        stderr(&[]),
        format!(
            "Checked 2 file(s) (3 function(s)) with 12 rule(s) and the declared contracts \
             {families}: no reports.\n"
        )
    );
    // Only contract rules selected: no rule besides the contracts.
    assert_eq!(
        stderr(&["--select", "EFF201"]),
        "Checked 2 file(s) (3 function(s)) with no rule and the declared contracts: no reports.\n"
    );
}

/// A method that rebinds an attribute the hash reads (`MUT107`, a heuristic rule) and bytes built
/// up over a parameter's items (`OPT103`): the reports of two opt-in rules.
const OPT_IN_REPORTS: &str = "class Key:\n    def __init__(self, name):\n        self.name = name\n\n    def __hash__(self):\n        return hash(self.name)\n\n    def __eq__(self, other):\n        return isinstance(other, Key) and self.name == other.name\n\n    def rename(self, name):\n        self.name = name\n\n\ndef join(parts: list[bytes]) -> bytes:\n    out = b\"\"\n    for part in parts:\n        out += part\n    return out\n";

#[test]
fn opt_in_rules_run_once_selected_and_the_removed_key_and_flags_are_refused() {
    let p = Project::new("opt_in_six");
    p.write("app.py", OPT_IN_REPORTS);
    let shown = vec!["MUT107".to_owned(), "OPT103".to_owned()];
    // Not run without a selection. Their prefixes and `ALL` run them and withhold these reports,
    // which are heuristic, unless `--heuristic` shows them.
    for args in [
        &[][..],
        &["--heuristic"],
        &["--select", "MUT,OPT"],
        &["--select", "ALL"],
    ] {
        let (code, codes, _) = plain(&p, args);
        assert_eq!((code, codes), (0, Vec::new()), "{args:?}");
    }
    let (code, codes, _) = plain(&p, &["--select", "MUT,OPT", "--heuristic"]);
    assert_eq!((code, &codes), (0, &shown));
    // Their codes select them, with their heuristic reports, which fail no run by default.
    let named = ["--extend-select", "MUT107,OPT103"];
    let (code, codes, _) = plain(&p, &named);
    assert_eq!((code, codes), (0, shown));
    assert_eq!(
        plain(&p, &[&named[..], &["--fail-on", "warning"]].concat()).0,
        1
    );
    // The removed flags are unknown to `heki check` and `heki server`.
    for args in [
        &["check", "--no-measured-heuristic"][..],
        &["check", "--measured-heuristic"],
        &["server", "--measured-heuristic"],
    ] {
        let (code, _, stderr) = p.heki(args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains("unexpected argument"), "{args:?}: {stderr}");
    }
    // The removed key is a configuration error that says what to write instead.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nmeasured-heuristic = false\n",
    );
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("`measured-heuristic` is removed"),
        "{stderr}"
    );
    // `heki rule` lists them as opt-in.
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    let (code, out, _) = p.heki(&["rule", "--all", "--output-format", "json"]);
    assert_eq!(code, 0);
    let rules: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    for code in ["MUT107", "OPT103", "OPT110", "OPT111", "OPT121", "OPT130"] {
        let rule = rules.iter().find(|r| r["code"] == code).unwrap();
        assert_eq!(rule["default_enabled"], false, "{code}");
    }
    let (_, text, _) = p.heki(&["rule", "--all"]);
    let row = |code: &str| {
        text.lines()
            .find(|l| l.starts_with(code))
            .unwrap()
            .to_owned()
    };
    for code in ["MUT107", "OPT103", "OPT120"] {
        assert!(row(code).contains(" opt-in "), "{}", row(code));
    }
}

/// A property of a read-only protocol that a helper without annotations rebinds: `MUT120`, an
/// experimental rule.
const READ_ONLY_VIEW: &str = "from typing import Protocol\n\n\nclass FieldView(Protocol):\n    @property\n    def required(self) -> bool: ...\n\n\ndef _flip(field):\n    field.required = not field.required\n\n\ndef decide(field: FieldView) -> None:\n    _flip(field)\n";

#[test]
fn a_prefix_and_all_select_every_stable_rule() {
    let p = Project::new("stable_rules");
    p.write("acc.py", TUPLE_GROWTH)
        .write("key.py", OPT_IN_REPORTS)
        .write("view.py", READ_ONLY_VIEW);
    let found = |args: &[&str]| -> Vec<(String, String)> {
        let all = [&["check", "--output-format", "json"][..], args].concat();
        let (code, stdout, stderr) = p.heki(&all);
        assert_eq!(code, 0, "{stdout}{stderr}");
        let diags: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        (diags.iter())
            .map(|d| {
                let text = |key: &str| d[key].as_str().unwrap().to_owned();
                (text("rule_code"), text("certainty"))
            })
            .collect()
    };
    let report = |code: &str, certainty: &str| (code.to_owned(), certainty.to_owned());
    // `ALL` and a prefix show the exact reports of the opt-in rules and count the others.
    let exact = [report("OPT103", "exact")];
    assert_eq!(found(&[]), []);
    for (selector, withheld) in [("OPT", 1), ("ALL", 2)] {
        assert_eq!(found(&["--select", selector]), exact, "{selector}");
        let (_, _, stderr) = p.heki(&["check", "--select", selector]);
        let note = format!("Not shown: {withheld} heuristic report(s)");
        assert!(stderr.contains(&note), "{selector}: {stderr}");
    }
    // `--heuristic` adds them. The experimental rule stays off until its code is selected.
    let every = found(&["--select", "ALL", "--heuristic"]);
    assert_eq!(
        every,
        [
            report("OPT103", "exact"),
            report("MUT107", "heuristic"),
            report("OPT103", "heuristic"),
        ]
    );
    let experimental = found(&["--select", "ALL", "--extend-select", "MUT120"]);
    assert_eq!(experimental[0], exact[0]);
    assert_eq!(experimental[1].0, "MUT120");
    // `ignore` removes a rule `ALL` selects.
    assert_eq!(found(&["--select", "ALL", "--ignore", "OPT103"]), []);
}

#[test]
fn all_does_not_ask_for_a_snapshot() {
    let p = Project::new("all_without_snapshot");
    p.write("app.py", "def add(a, b):\n    return a + b\n");
    let warned = |selector: &str| {
        let (code, _, stderr) = p.heki(&["check", "--select", selector]);
        assert_eq!(code, 0, "{stderr}");
        stderr.contains("warning: `MUT103` is enabled but ")
    };
    // Neither without a snapshot nor with one that holds no effect summaries.
    assert_eq!(["ALL", "MUT", "MUT103"].map(warned), [false, false, true]);
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    assert_eq!(["ALL", "MUT", "MUT103"].map(warned), [false, false, true]);
}

/// One exact report of each of `OPT101`, `OPT102` and `OPT113` (slower code in loops) and
/// `DATA101` (a DataFrame grown by concatenation), the examples of their rule pages.
const SLOWER_CODE: [(&str, &str); 4] = [
    (
        "concat.py",
        "def squares(n: int) -> list[int]:\n    out = []\n    for i in range(n):\n        \
         out = out + [i * i]\n    return out\n",
    ),
    (
        "merge.py",
        "def squares(n: int) -> dict[int, int]:\n    d = {}\n    for i in range(n):\n        \
         d = {**d, i: i * i}\n    return d\n",
    ),
    (
        "joins.py",
        "def attach(orders: list[dict[str, int]], customers: list[dict[str, int]]):\n    \
         out = []\n    for order in orders:\n        for customer in customers:\n            \
         if order[\"customer_id\"] == customer[\"id\"]:\n                \
         out.append(customer)\n    return out\n",
    ),
    (
        "frames.py",
        "import pandas as pd\n\n\ndef load(chunks: list[pd.DataFrame]) -> pd.DataFrame:\n    \
         df = pd.DataFrame()\n    for chunk in chunks:\n        df = pd.concat([df, chunk])\n    \
         return df\n",
    ),
];

#[test]
fn the_default_set_is_twelve_rules_and_fix_applies_the_two_rewrites() {
    let p = Project::new("default_set_twelve");
    for (path, text) in SLOWER_CODE {
        p.write(path, text);
    }
    let exact = |path: &str, code: &str| [path, code, "exact", "warning"].map(str::to_owned);
    let reports = |args: &[&str]| -> Vec<[String; 4]> {
        let all = [&["check", "--output-format", "json"][..], args].concat();
        let (code, stdout, stderr) = p.heki(&all);
        assert_eq!(code, 0, "{stdout}{stderr}");
        let diags: Vec<serde_json::Value> = serde_json::from_str(&stdout).unwrap();
        (diags.iter())
            .map(|d| {
                ["path", "rule_code", "certainty", "severity"]
                    .map(|key| d[key].as_str().unwrap().to_owned())
            })
            .collect()
    };
    // A run without a selection reports three of the four, and passes.
    let found = [
        exact("concat.py", "OPT101"),
        exact("frames.py", "DATA101"),
        exact("merge.py", "OPT102"),
    ];
    assert_eq!(reports(&[]), found);
    let (_, stdout, stderr) = p.heki(&["check"]);
    assert_eq!(
        stdout.matches("[safe fix: `heki check --fix`]").count(),
        2,
        "{stdout}"
    );
    assert!(
        stderr.contains("Checked 4 file(s) (8 function(s)) with 12 rule(s) for changes to objects other code holds, blocking calls and other side effects, slow pandas and NumPy building, slow code in loops, and imports: no errors, 3 warning(s)."),
        "{stderr}"
    );
    // `--fix` applies the two rewrites, and leaves the files of the rules without one.
    for fixed in [
        "Fixed 2 issue(s) in 2 file(s).\n",
        "Fixed 0 issue(s) in 0 file(s).\n",
    ] {
        let (code, _, stderr) = p.heki(&["check", "--fix"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stderr.starts_with(fixed), "{stderr}");
        assert_eq!(
            p.read("concat.py"),
            "def squares(n: int) -> list[int]:\n    out = []\n    for i in range(n):\n        \
             out.append(i * i)\n    return out\n"
        );
        assert_eq!(
            p.read("merge.py"),
            "def squares(n: int) -> dict[int, int]:\n    d = {}\n    for i in range(n):\n        \
             d.update({i: i * i})\n    return d\n"
        );
        for (path, text) in &SLOWER_CODE[2..] {
            assert_eq!(p.read(path), *text, "{path}");
        }
    }
    assert_eq!(reports(&[]), found[1..2]);
    // The same loops in test code are not reported.
    let tests = Project::new("default_set_twelve_tests");
    for (path, text) in SLOWER_CODE {
        tests.write(&format!("tests/{path}"), text);
    }
    let (code, stdout, stderr) = tests.heki(&["check"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(stderr.contains(": no reports."), "{stderr}");
}

/// A blocking call on the event loop (`EFF101`, a bug) and two loops that compute the right
/// result slowly (`OPT103` and `OPT110`, slowdowns).
const BUG_AND_SLOWDOWNS: &str = "import time


async def handler(url):
    time.sleep(1)
    return url


def join(parts: list[bytes]) -> bytes:
    out = b\"\"
    for part in parts:
        out += part
    return out


def hits(probes, n):
    known = list(range(n))
    found = 0
    for p in probes:
        if int(p) in known:
            found += 1
    return found
";

#[test]
fn the_text_output_counts_errors_and_warnings_in_the_report_order() {
    let p = Project::new("bugs_and_improvements");
    // The two slowdown rules are opt-in.
    p.write("app.py", BUG_AND_SLOWDOWNS).write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"OPT103\", \"OPT110\"]\n",
    );
    let concise =
        |args: &[&str]| p.heki(&[&["check", "--output-format", "concise"][..], args].concat());
    let blocking = "app.py:5:5: EFF101 [error] `handler` runs the waiting call `time.sleep` on the event loop\n";
    let improvements = "app.py:12:9: OPT103 [warning, heuristic] concatenating to `out` copies the whole `bytes` each time \
         it runs in the loop\n\
         app.py:20:12: OPT110 [warning] `... in known` scans the list each time it runs in the loop\n";
    // The concise format has no heading and keeps the report order. The summary counts the
    // errors and the warnings, and the heuristic reports among them.
    let (code, out, err) = concise(&[]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(out, format!("{blocking}{improvements}"));
    assert!(
        !out.contains("Improvements") && !out.contains("Possible bugs"),
        "{out}"
    );
    assert!(
        err.starts_with("\nFound 1 error(s) and 2 warning(s) in 1 file(s) (1 heuristic).\n"),
        "{err}"
    );
    // The full format has no heading either, and keeps the same order.
    let (_, full, _) = p.heki(&["check"]);
    assert!(
        !full.contains("Improvements") && !full.contains("Possible bugs"),
        "{full}"
    );
    let at = |site: &str| full.find(site).unwrap();
    assert!(
        at("app.py:5:5: EFF101") < at("app.py:12:9: OPT103")
            && at("app.py:12:9: OPT103") < at("app.py:20:12: OPT110"),
        "{full}"
    );
    // Warnings alone do not fail the run, and the line says what was checked.
    let (code, out, err) = concise(&["--ignore", "EFF101"]);
    assert_eq!((code, out.as_str()), (0, improvements), "{err}");
    assert!(
        err.starts_with(
            "\nChecked 1 file(s) (4 function(s)) with 13 rule(s) for changes to objects other code \
             holds, blocking calls and other side effects, slow pandas and NumPy building, \
             slow code in loops, and imports: no errors, 2 \
             warning(s) (1 heuristic).\n"
        ),
        "{err}"
    );
    // JSON keeps the report order and gives each report its rule's consequence.
    let (_, json, _) = p.heki(&["check", "--output-format", "json"]);
    let reports: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
    let consequences: Vec<&str> = (reports.iter())
        .map(|r| r["consequence"].as_str().unwrap())
        .collect();
    assert_eq!(consequences, ["bug", "slowdown", "slowdown"]);
    // With a baseline, the regressions are counted in the same way.
    let (code, _, err) = concise(&[
        "--ignore",
        "EFF101",
        "--baseline",
        "b.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{err}");
    p.write(
        "more.py",
        "def more(chunks: list[bytes]) -> bytes:\n    out = b\"\"\n    for c in chunks:\n        out += c\n    return out\n",
    );
    let (code, _, err) = concise(&["--ignore", "EFF101", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("\nFound 1 Ratchet regression(s) in 2 file(s): 1 warning(s) (1 heuristic).\n"),
        "{err}"
    );
}

/// Each contract kind with an `unresolved` key reports the unresolved accesses through a rule of
/// its own: `ignore` naming that rule makes the setting do nothing, and the run says so.
#[test]
fn an_unresolved_setting_whose_rule_is_ignored_is_warned_about() {
    let p = Project::new("unresolved_ignored");
    p.write("pkg/__init__.py", "").write(
        "pkg/m.py",
        "class Parser:\n    results: list[int] = []\n\n\ndef f(p):\n    return p.results\n",
    );
    let contracts = "\
[[tool.heki.write-owners]]\nname = \"w\"\ntargets = [\"pkg.m.Parser.results\"]\nallowed-writers = [\"pkg.m.Parser.*\"]\nunresolved = \"unique\"\n\n\
[[tool.heki.read-owners]]\nname = \"r\"\ntargets = [\"pkg.m.Parser.results\"]\nallowed-readers = [\"pkg.m.Parser\"]\nunresolved = \"report\"\n\n\
[[tool.heki.call-owners]]\ntargets = [\"pkg.m.Parser.results\"]\nallowed-callers = [\"pkg.m.Parser\"]\nunresolved = \"report\"\n\n\
[[tool.heki.import-boundaries]]\nname = \"i\"\nimporters = [\"pkg.*\"]\nforbid-imports = [\"os\"]\nunresolved = \"report\"\n\n\
[[tool.heki.read-owners]]\nname = \"quiet\"\ntargets = [\"pkg.m.Parser.results\"]\nallowed-readers = [\"pkg.m.Parser\"]\n";
    let toml =
        |lint: &str| format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\n{lint}\n\n{contracts}");
    p.write(
        "pyproject.toml",
        &toml("ignore = [\"MUT205\", \"MUT206\", \"MUT207\", \"IMP202\"]"),
    );
    let (_, _, err) = p.check(&["--no-cache"]);
    let warnings: Vec<&str> = err.lines().filter(|l| l.starts_with("warning:")).collect();
    assert_eq!(
        warnings,
        [
            "warning: `lint.ignore` turns off `MUT205`, so `unresolved = \"unique\"` of the write-owners contract `w` reports nothing: take `MUT205` out of `lint.ignore`, or set `unresolved = \"ignore\"`",
            "warning: `lint.ignore` turns off `MUT206`, so `unresolved = \"report\"` of the read-owners contract `r` reports nothing: take `MUT206` out of `lint.ignore`, or set `unresolved = \"ignore\"`",
            "warning: `lint.ignore` turns off `MUT207`, so `unresolved = \"report\"` of the call-owners contract `pkg.m.Parser.results` reports nothing: take `MUT207` out of `lint.ignore`, or set `unresolved = \"ignore\"`",
            "warning: `lint.ignore` turns off `IMP202`, so `unresolved = \"report\"` of the import-boundaries contract `i` reports nothing: take `IMP202` out of `lint.ignore`, or set `unresolved = \"ignore\"`",
        ],
        "{err}"
    );
    // The rules run whatever `select` names.
    for lint in ["select = [\"EFF101\"]", "extend-select = [\"MUT201\"]"] {
        p.write("pyproject.toml", &toml(lint));
        let (_, _, err) = p.check(&["--no-cache"]);
        assert!(!err.contains("reports nothing"), "{lint}: {err}");
    }
}
