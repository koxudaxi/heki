//! A run with a Ratchet baseline end to end through the real binary: `check`, `--diff` and
//! `--fix` work from the one set of reports the run shows, so a report the baseline holds is
//! neither shown, previewed nor fixed, and a baseline that cannot be read stops the run before
//! a file is written. `--update-baseline` with `--select` keeps the entries of the rules the run
//! left out.

mod common;

use common::Project;

/// A quadratic concatenation in a loop: an exact `OPT101` report with a safe fix.
const SLOW: &str = "def concat(items):\n    out = []\n    for x in items:\n        out = out + [x]\n    return out\n";
/// The same report in another function.
const SLOW_TOO: &str = "\n\ndef concat_too(items):\n    out = []\n    for x in items:\n        out = out + [x]\n    return out\n";
/// A call that always blocks the event loop: an exact `EFF101` report.
const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// A project whose configuration names the baseline `base.toml`.
fn with_baseline(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n",
    );
    p
}

fn record(p: &Project, args: &[&str]) {
    let mut all = vec!["--update-baseline"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

/// The baseline entries of `p` as `path rule`, sorted.
fn entries(p: &Project) -> Vec<String> {
    let base: toml::Value = toml::from_str(&p.read("base.toml")).unwrap();
    let field = |e: &toml::Value, name: &str| e[name].as_str().unwrap().to_owned();
    let mut out: Vec<String> = (base["entries"].as_array().into_iter().flatten())
        .map(|e| format!("{} {}", field(e, "path"), field(e, "rule_code")))
        .collect();
    out.sort();
    out
}

#[test]
fn a_report_the_baseline_holds_is_neither_shown_previewed_nor_fixed() {
    let p = with_baseline("baseline_fix_held");
    p.write("a.py", SLOW);
    record(&p, &[]);
    let (code, stdout, stderr) = p.check(&[]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    let (code, stdout, stderr) = p.check(&["--diff"]);
    assert_eq!((code, stdout.as_str()), (0, ""), "{stderr}");
    assert!(
        stderr.contains("Would fix 0 issue(s) in 0 file(s)."),
        "{stderr}"
    );
    let (code, _, stderr) = p.check(&["--fix"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Fixed 0 issue(s) in 0 file(s)."),
        "{stderr}"
    );
    assert_eq!(p.read("a.py"), SLOW);

    // A report past the baseline is shown, previewed and fixed; the one it holds stays.
    p.write("a.py", &format!("{SLOW}{SLOW_TOO}"));
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.starts_with(
            "Improvements: slower code that computes the right result\na.py:11:9: OPT101 "
        ),
        "{stdout}"
    );
    assert_eq!(stdout.matches("OPT101").count(), 1, "{stdout}");
    let (code, stdout, stderr) = p.check(&["--diff"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        stdout.matches("+        out.append(x)").count(),
        1,
        "{stdout}"
    );
    assert!(stdout.contains("@@ -8,"), "{stdout}");
    let (code, _, stderr) = p.check(&["--fix"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Fixed 1 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    let fixed = SLOW_TOO.replace("out = out + [x]", "out.append(x)");
    assert_eq!(p.read("a.py"), format!("{SLOW}{fixed}"));
}

/// Against a baseline a regression is shown wherever it is: a `--touched` run leaves the report
/// the baseline holds in the touched file, and counts the fix of the shown regression in the
/// other file as not applied.
#[test]
fn a_touched_run_fixes_only_what_it_shows_against_the_baseline() {
    let p = with_baseline("baseline_fix_touched");
    p.write("a.py", SLOW);
    record(&p, &[]);
    p.write("b.py", SLOW);
    let (code, stdout, stderr) = p.check(&["--touched", "a.py", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stdout.starts_with(
            "Improvements: slower code that computes the right result\nb.py:4:9: OPT101 "
        ),
        "{stdout}"
    );
    for args in [
        &["--diff", "--touched", "a.py"][..],
        &["--fix", "--touched", "a.py"],
    ] {
        let (_, stdout, stderr) = p.check(args);
        assert!(!stdout.contains("+++"), "{stdout}");
        assert!(
            stderr.contains("note: 1 fix(es) in files outside the touched ones not applied"),
            "{stderr}"
        );
        assert_eq!((p.read("a.py"), p.read("b.py")), (SLOW.into(), SLOW.into()));
    }
}

#[test]
fn a_baseline_that_cannot_be_read_stops_fix_and_diff_before_any_write() {
    let p = with_baseline("baseline_fix_broken");
    p.write("a.py", SLOW).write("base.toml", "version = [\n");
    for args in [&["--fix"][..], &["--diff"]] {
        let (code, stdout, stderr) = p.check(args);
        assert_eq!((code, stdout.as_str()), (2, ""), "{stderr}");
        assert!(stderr.contains("base.toml"), "{stderr}");
        assert!(!stderr.contains("Fixed"), "{stderr}");
        assert_eq!(p.read("a.py"), SLOW);
    }
    p.write("pyproject.toml", "[project]\nname = \"t\"\n");
    let (code, _, stderr) = p.check(&["--fix", "--update-baseline"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("`--update-baseline` needs a baseline file"),
        "{stderr}"
    );
    assert_eq!(p.read("a.py"), SLOW);
}

/// A run with `--select` judges only the entries of the rules it ran: it keeps the others, a
/// stale one and one of a deleted file among them, for a run of their rule to decide.
#[test]
fn an_update_with_select_keeps_the_entries_of_the_rules_it_left_out() {
    let p = with_baseline("baseline_update_select");
    let both = format!("{BLOCKING}\n\n{SLOW}");
    p.write("a.py", &both).write("gone.py", &both);
    record(&p, &[]);
    let full = p.read("base.toml");
    record(&p, &["--select", "OPT101"]);
    assert_eq!(p.read("base.toml"), full);
    assert_eq!(p.check(&[]).0, 0);

    // The fixed `OPT101` report and the deleted file's `OPT101` entry go; the `EFF101` entries
    // stay, the stale one of `a.py` too.
    p.write("a.py", "async def handler():\n    pass\n");
    std::fs::remove_file(p.dir.join("gone.py")).unwrap();
    record(&p, &["--select", "OPT101"]);
    assert_eq!(entries(&p), ["a.py EFF101", "gone.py EFF101"]);
    let (code, _, stderr) = p.check(&[]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("can shrink"), "{stderr}");
    record(&p, &[]);
    assert_eq!(entries(&p), Vec::<String>::new());
}
