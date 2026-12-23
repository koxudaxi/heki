//! The entries of a Ratchet baseline and the reports a run withholds, end to end through the real
//! binary. A rule that `ALL` or a prefix selects shows its exact reports only. An entry that one
//! of its other reports matches stays through `--update-baseline`, shrinks with the code, and is
//! judged the same way by `baseline-exact` and `report-unused-suppressions`. A withheld report no
//! entry allows is not recorded, and the line that counts the withheld reports counts those alone.

mod common;

use common::Project;

/// A method that rebinds an attribute the hash reads: a heuristic `MUT107` report.
const KEY: &str = "class Key:\n    def __init__(self, name):\n        self.name = name\n\n    def __hash__(self):\n        return hash(self.name)\n\n    def __eq__(self, other):\n        return isinstance(other, Key) and self.name == other.name\n\n    def rename(self, name):\n        self.name = name\n";

/// Its entry in the baseline.
const KEY_ENTRY: &str = "  { rule_code = \"MUT107\", path = \"key.py\", qualname = \"Key.rename\", target = \"Key.name->__hash__\", heuristic = 1 },\n";

/// A project that selects every stable rule and compares with `base.toml`, with `lint` below its
/// selection.
fn project(name: &str, lint: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"ALL\"]\n{lint}"
        ),
    );
    p
}

/// `heki check <args>`, which must exit with `code`: its stderr.
fn check(p: &Project, args: &[&str], code: i32) -> String {
    let (found, stdout, stderr) = p.heki(&[&["check"], args].concat());
    assert_eq!(found, code, "{args:?}: {stdout}{stderr}");
    stderr
}

/// The lines of the entries in `base.toml`.
fn entries(p: &Project) -> String {
    (p.read("base.toml").split_inclusive('\n'))
        .filter(|line| line.contains("rule_code"))
        .collect()
}

#[test]
fn an_entry_a_withheld_report_matches_stays_until_the_code_is_fixed() {
    for (name, lint, removed) in [
        (
            "withheld_plain",
            "",
            "note: baseline entry key.py::Key.rename MUT107 `Key.name->__hash__` can shrink 1 -> 0",
        ),
        (
            "withheld_unused",
            "report-unused-suppressions = true\n",
            "error: baseline entry key.py::Key.rename MUT107 `Key.name->__hash__` matched no report",
        ),
        (
            "withheld_exact",
            "baseline-exact = true\n",
            "error: baseline entry key.py::Key.rename MUT107 `Key.name->__hash__` matched no report",
        ),
    ] {
        let p = project(name, lint);
        p.write("key.py", KEY);
        check(&p, &["--heuristic", "--update-baseline"], 0);
        assert_eq!(entries(&p), KEY_ENTRY);
        let recorded = p.read("base.toml");
        // The same report in a new file: withheld, it is neither shown nor recorded.
        p.write("other.py", KEY);
        for args in [&[][..], &["--update-baseline"]] {
            let stderr = check(&p, args, 0);
            assert!(!stderr.contains("baseline entry"), "{args:?}: {stderr}");
            assert_eq!(p.read("base.toml"), recorded, "{args:?}");
        }
        p.write("key.py", "class Key:\n    pass\n");
        let stderr = check(&p, &[], i32::from(removed.starts_with("error")));
        assert!(stderr.contains(removed), "{stderr}");
        check(&p, &["--update-baseline"], 0);
        assert_eq!(entries(&p), "");
        let stderr = check(&p, &[], 0);
        assert!(!stderr.contains("baseline entry"), "{stderr}");
    }
}

/// One `async def` for each name of `functions`, waiting in turn for the seconds listed: a wait
/// for `s`, which may be zero, is a heuristic `EFF101` report, and one for `1` an exact one.
fn waits(functions: &[(&str, &[&str])]) -> String {
    let mut out = "import time\n".to_owned();
    for (name, seconds) in functions {
        out.push_str(&format!("\n\nasync def {name}(s):\n"));
        for s in *seconds {
            out.push_str(&format!("    time.sleep({s})\n"));
        }
    }
    out
}

fn wait_entry(function: &str, counts: &str) -> String {
    format!(
        "  {{ rule_code = \"EFF101\", path = \"app.py\", qualname = \"{function}\", \
         target = \"time.sleep\"{counts} }},\n"
    )
}

#[test]
fn an_entry_keeps_the_sites_its_shown_and_withheld_reports_fill() {
    let p = project("withheld_sites", "baseline-exact = true\n");
    let update = ["--update-baseline"];
    p.write("app.py", &waits(&[("f", &["1", "s", "s"])]));
    check(&p, &["--heuristic", "--update-baseline"], 0);
    let three = wait_entry("f", ", count = 3, heuristic = 2");
    assert_eq!(entries(&p), three);
    check(&p, &[], 0);
    // More withheld sites than the entry allows raise no count.
    p.write("app.py", &waits(&[("f", &["1", "s", "s", "s"])]));
    check(&p, &[], 0);
    check(&p, &update, 0);
    assert_eq!(entries(&p), three);
    // One withheld site fewer: the check and the update agree on what is left.
    p.write("app.py", &waits(&[("f", &["1", "s"])]));
    let stderr = check(&p, &[], 1);
    assert!(
        stderr.contains("error: baseline entry app.py::f EFF101 `time.sleep` can shrink 3 -> 2"),
        "{stderr}"
    );
    check(&p, &update, 0);
    assert_eq!(entries(&p), wait_entry("f", ", count = 2, heuristic = 1"));
    check(&p, &[], 0);
    // The exact site moves to `g`: `--accept-moves` leaves `f` the site its withheld report fills.
    p.write("app.py", &waits(&[("f", &["s"]), ("g", &["1"])]));
    let stderr = check(&p, &["--update-baseline", "--accept-moves"], 0);
    assert!(
        stderr.contains("EFF101 `time.sleep` -> app.py::g (1 site(s))"),
        "{stderr}"
    );
    let moved = [wait_entry("f", ", heuristic = 1"), wait_entry("g", "")].concat();
    assert_eq!(entries(&p), moved);
    check(&p, &[], 0);
}

/// A file before version 2 counts reports, and the rewrite counts their sites.
#[test]
fn a_file_of_version_1_keeps_the_entry_of_a_withheld_report() {
    let p = project("withheld_version_1", "");
    p.write("key.py", KEY).write(
        "base.toml",
        "[[entries]]\npath = \"key.py\"\nqualname = \"Key.rename\"\nrule_code = \"MUT107\"\n\
         target = \"Key.name->__hash__\"\ncount = 1\n",
    );
    check(&p, &["--update-baseline"], 0);
    let base: toml::Value = toml::from_str(&p.read("base.toml")).unwrap();
    assert_eq!(base["version"].as_integer(), Some(3));
    let entries = base["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{base}");
    for field in ["count", "heuristic"] {
        assert_eq!(entries[0][field].as_integer(), Some(1), "{base}");
    }
}

/// The line on withheld reports counts what `--heuristic` adds to the run: a report an entry
/// allows is not among them.
#[test]
fn the_line_on_withheld_reports_leaves_out_those_an_entry_allows() {
    let p = project("withheld_line", "");
    p.write("key.py", KEY);
    check(&p, &["--heuristic", "--update-baseline"], 0);
    let watched = || {
        let out = common::heki_command()
            .args(["check", "--select", "ALL", "--watch"])
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        String::from_utf8(out.stderr).unwrap()
    };
    let prompt = || {
        let (code, stdout, stderr) = p.heki(&[
            "check",
            "--select",
            "ALL",
            "--generate-prompt",
            "--output-format",
            "json",
        ]);
        assert_eq!(code, 0, "{stderr}");
        let prompt: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        prompt["diagnostics"]["heuristic_reports_withheld"].clone()
    };
    let stderr = check(&p, &["--select", "ALL"], 0);
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    assert!(!watched().contains("Not shown:"), "{}", watched());
    assert_eq!(prompt(), 0);
    // A second file with the report: one is past the entries, wherever a `--touched` run looks.
    p.write("other.py", KEY);
    let note = "Not shown: 1 heuristic report(s)";
    for args in [
        &["--select", "ALL"][..],
        &["--select", "ALL", "--touched", "key.py"],
    ] {
        let stderr = check(&p, args, 0);
        assert!(stderr.contains(note), "{args:?}: {stderr}");
    }
    assert!(watched().contains(note), "{}", watched());
    assert_eq!(prompt(), 1);
    // As many as `--heuristic` shows.
    let (_, stdout, _) = p.heki(&["check", "--heuristic", "--output-format", "concise"]);
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    assert!(stdout.starts_with("other.py:12:9: MUT107 "), "{stdout}");
}

/// `MUT103` compares with the effect summaries of the snapshot, which `heki snapshot` writes when
/// the rule is enabled: without them the rule did not run, so nothing it could match is unused.
#[test]
fn a_snapshot_without_effects_judges_nothing_of_mut103() {
    let entry = "  { rule_code = \"MUT103\", path = \"api.py\", qualname = \"add\", target = \"mutates_params:items\", heuristic = 1 },\n";
    let api = "def add(items, x):  # heki: ignore[MUT103]\n    return items + [x]\n";
    for (name, writes, judged) in [
        ("snapshot_api_only", "MUT107", false),
        ("snapshot_effects", "MUT103", true),
    ] {
        let p = project(
            name,
            "report-unused-suppressions = true\nbaseline-exact = true\n",
        );
        let config = p.read("pyproject.toml");
        p.write("api.py", api).write(
            "base.toml",
            &format!("version = 8\nwritten-by = \"0.37.0\"\nentries = [\n{entry}]\n"),
        );
        p.write("pyproject.toml", &config.replace("ALL", writes));
        assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
        let snapshot = p.read(".heki-summary-snapshot.json");
        let snapshot: serde_json::Value = serde_json::from_str(&snapshot).unwrap();
        assert_eq!(snapshot.get("functions").is_some(), judged, "{snapshot}");
        p.write("pyproject.toml", &config);
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", "concise"]);
        assert_eq!(code, i32::from(judged), "{name}: {stdout}{stderr}");
        assert_eq!(stdout.contains("unused-suppression"), judged, "{stdout}");
        let unused = "error: baseline entry api.py::add MUT103 `mutates_params:items` matched no";
        assert_eq!(stderr.contains(unused), judged, "{stderr}");
        p.heki(&["check", "--fix"]);
        assert_eq!(p.read("api.py") == api, !judged, "{}", p.read("api.py"));
        check(&p, &["--update-baseline"], 0);
        assert_eq!(entries(&p) == entry, !judged, "{}", entries(&p));
    }
}
