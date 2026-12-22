//! How output groups the loop rules (`EFF102`, `EFF103`): more than ten loops that reach one API
//! in the same helper are one report with a count, and suppressions, baselines and the filters of a run still see
//! each of them (end to end, through the real binary and the real server).

mod common;

use common::Project;
use common::lsp::{Lsp, uri, uri_in};
use serde_json::{Value, json};

/// Helpers that make a client or send a statement, always or under a condition.
const NET: &str = r#"import sqlite3

import requests


def fetch(url: str) -> str:
    return requests.get(url, timeout=5).text


def maybe_fetch(url: str) -> str:
    if url.startswith("http"):
        return requests.get(url, timeout=5).text
    return ""


def load(key: str, conn: sqlite3.Connection) -> object:
    return conn.execute("SELECT v FROM t WHERE k = ?", (key,)).fetchone()


def maybe_load(key: str, conn: sqlite3.Connection) -> object:
    if key:
        return conn.execute("SELECT v FROM t WHERE k = ?", (key,)).fetchone()
    return None
"#;

/// A module of `n` functions that each run `call`, a call of `app.net`, once per item.
fn loops(n: usize, call: &str) -> String {
    let function = |i| {
        format!(
            "\n\ndef loop_{i:02}(items: list[str], conn: sqlite3.Connection) -> None:\n    for item in items:\n        {call}\n"
        )
    };
    let functions: Vec<String> = (0..n).map(function).collect();
    format!(
        "import sqlite3\n\nimport requests\n\nfrom app import net\n{}",
        functions.concat()
    )
}

const FETCH: &str = "net.fetch(item)";
const MAYBE_FETCH: &str = "net.maybe_fetch(item)";
const LOAD: &str = "net.load(item, conn)";
const MAYBE_LOAD: &str = "net.maybe_load(item, conn)";

/// A project with [`NET`] and each of `files`.
fn project(name: &str, files: &[(&str, &str)]) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "").write("app/net.py", NET);
    for (rel, text) in files {
        p.write(rel, text);
    }
    p
}

const CONCISE: [&str; 2] = ["--output-format", "concise"];

/// The lines of `heki check --heuristic <args>` in the concise format.
fn shown(p: &Project, args: &[&str]) -> Vec<String> {
    let (_, stdout, _) = p.check(&[&CONCISE[..], args].concat());
    stdout.lines().map(str::to_owned).collect()
}

/// The count a folded report of the loops that end at `target` closes with.
fn more(n: usize, target: &str) -> String {
    format!(" (+{n} more calls in loops that reach `{target}` in the same function)")
}

#[test]
fn loops_ending_at_one_call_fold_beyond_ten() {
    for (call, code, certainty, target) in [
        (FETCH, "EFF102", "exact", "requests.get"),
        (MAYBE_FETCH, "EFF102", "heuristic", "requests.get"),
        (LOAD, "EFF103", "exact", "sqlite3.Connection.execute"),
        (
            MAYBE_LOAD,
            "EFF103",
            "heuristic",
            "sqlite3.Connection.execute",
        ),
    ] {
        let reports = |n: usize| {
            let p = project("loop_fold", &[("app/jobs.py", &loops(n, call))]);
            let (_, stdout, _) = p.check(&["--output-format", "json"]);
            let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
            for (format, mark) in [
                ("sarif", format!("\"ruleId\": \"{code}\"")),
                ("github", "::warning file=".to_owned()),
                ("concise", format!(": {code} ")),
            ] {
                let (_, stdout, _) = p.check(&["--output-format", format]);
                assert_eq!(
                    stdout.matches(&mark).count(),
                    reports.len(),
                    "{format}: {stdout}"
                );
            }
            reports
        };
        let ten = reports(10);
        assert_eq!(ten.len(), 10, "{call}");
        let [folded] = &reports(11)[..] else {
            panic!("{call}: not one report");
        };
        // The first loop's own report, with the count of the others at the end of its message.
        let alone = ten[0]["message"].as_str().unwrap();
        assert!(!alone.contains("more calls in loops"), "{alone}");
        let mut expected = ten[0].clone();
        expected["message"] = format!("{alone}{}", more(10, target)).into();
        assert_eq!(folded, &expected);
        assert_eq!(
            (&folded["rule_code"], &folded["certainty"]),
            (&json!(code), &json!(certainty))
        );
        let hops: Vec<&Value> = (folded["related"].as_array().unwrap().iter())
            .map(|hop| &hop["path"])
            .collect();
        assert_eq!(hops, ["app/jobs.py", "app/net.py"]);
        assert_eq!(folded["fix"], Value::Null);
    }
}

#[test]
fn loops_fold_by_the_call_they_end_at_the_rule_and_the_tier() {
    // A client made in the loop itself is a fix of its own.
    let direct = loops(12, "requests.get(item, timeout=5)");
    let p = project("loop_fold_direct", &[("app/jobs.py", &direct)]);
    assert_eq!(shown(&p, &[]).len(), 12);
    // So is each of the calls one function makes, also under a condition.
    for call in ["requests.get(item)", "item and requests.get(item)"] {
        let body = format!("    for item in items:\n        {call}\n").repeat(12);
        let one = format!("import requests\n\n\ndef run(items: list[str]) -> None:\n{body}");
        p.write("app/jobs.py", &one);
        assert_eq!(shown(&p, &[]).len(), 12, "{call}");
    }
    // Six loops of each kind: twelve reports of a rule, but six of each tier.
    let kinds = [
        ("app/a.py", loops(6, FETCH)),
        ("app/b.py", loops(6, MAYBE_FETCH)),
        ("app/c.py", loops(6, LOAD)),
        ("app/d.py", loops(6, MAYBE_LOAD)),
    ];
    let files: Vec<(&str, &str)> = kinds.iter().map(|(rel, text)| (*rel, &**text)).collect();
    let p = project("loop_fold_apart", &files);
    assert_eq!(shown(&p, &[]).len(), 24);
    // Two calls in each loop, a client and a statement: a report of each rule.
    let both = loops(11, "net.load(net.fetch(item), conn)");
    let p = project("loop_fold_rules", &[("app/jobs.py", &both)]);
    let lines = shown(&p, &[]);
    assert_eq!(lines.len(), 2, "{lines:#?}");
    assert!(lines[0].ends_with(&more(10, "sqlite3.Connection.execute")));
    assert!(lines[1].ends_with(&more(10, "requests.get")));
}

#[test]
fn a_folded_loop_is_suppressed_and_baselined_on_its_own() {
    let eleven = loops(11, MAYBE_FETCH);
    let p = project("loop_fold_baseline", &[("app/jobs.py", &eleven)]);
    let first = shown(&p, &[]);
    assert_eq!(first.len(), 1, "{first:#?}");
    // Without the loop shown, the other ten are below the threshold.
    let ignored = format!("{MAYBE_FETCH}  # heki: ignore[EFF102]");
    p.write("app/jobs.py", &eleven.replacen(MAYBE_FETCH, &ignored, 1));
    let rest = shown(&p, &[]);
    assert_eq!(rest.len(), 10, "{rest:#?}");
    // The baseline has an entry of each loop, and holds them all.
    p.write("app/jobs.py", &eleven);
    let baseline = ["--baseline", "b.toml"];
    let update = [&baseline[..], &["--update-baseline"]].concat();
    assert_eq!(p.check(&update).0, 0);
    let written = p.read("b.toml");
    for i in 0..11 {
        assert_eq!(
            written.matches(&format!("loop_{i:02}")).count(),
            1,
            "{written}"
        );
    }
    assert_eq!(p.check(&baseline).0, 0);
    // A new loop is a regression of its own: it is shown, not a count of the loops held.
    p.write("app/jobs.py", &loops(12, MAYBE_FETCH));
    let new = shown(&p, &baseline);
    assert_eq!(new.len(), 1, "{new:#?}");
    assert!(
        new[0].starts_with("app/jobs.py:65:9: EFF102 ") && !new[0].contains("more calls in loops"),
        "{new:#?}"
    );
}

#[test]
fn loops_fold_by_the_api_a_helper_calls() {
    let get = "requests.get(url, timeout=5).text";
    let post = "requests.post(url, timeout=5).text";
    // The helper's `retry` decides which call a loop makes: six loops pass each value.
    for (name, second, reports) in [("one_api", get, 1), ("two_apis", post, 12)] {
        let helper = format!(
            "import requests\n\n\ndef fetch(url: str, retry: bool) -> str:\n    if retry:\n        return {get}\n    return {second}\n"
        );
        let calling =
            |call: &str| loops(6, call).replace("from app import net", "from app import either");
        let p = project(
            &format!("loop_fold_{name}"),
            &[
                ("app/either.py", &helper),
                ("app/a.py", &calling("either.fetch(item, True)")),
                ("app/b.py", &calling("either.fetch(item, False)")),
            ],
        );
        let lines = shown(&p, &[]);
        assert_eq!(lines.len(), reports, "{name}: {lines:#?}");
        assert!(
            lines.iter().all(|l| l.contains("[warning]")),
            "{name}: {lines:#?}"
        );
    }
}

/// `store.fetch` of the package `app` and `fetch` of its module `store` are both
/// `app.store.fetch`, and two functions: a loop in the one is not one of the loops reaching the
/// other.
#[test]
fn helpers_of_one_dotted_name_stay_apart() {
    let p = project("loop_fold_dotted", &[("app/jobs.py", &loops(10, FETCH))]);
    p.write("app/jobs.py", &p.read("app/jobs.py").replace("import net", "import store as net"))
        .write(
            "app/__init__.py",
            "import requests\n\n\nclass store:\n    @staticmethod\n    def fetch(urls: list[str]) -> None:\n        for url in urls:\n            requests.get(url)\n",
        )
        .write("app/store.py", NET);
    let lines = shown(&p, &[]);
    assert_eq!(lines.len(), 11, "{lines:#?}");
}

/// After an edit of the helper, the run that takes the cache prints what a run without it prints,
/// also where the checks of the callers are not run again.
#[test]
fn an_edited_helper_keeps_its_callers_in_one_group() {
    let querying = "import requests\n\n\ndef wait(url: str) -> None:\n    if url:\n        requests.get(url, timeout=5)\n\n\ndef local(urls: list[str]) -> None:\n    for url in urls:\n        wait(url)\n";
    let sending = |second: &str| {
        format!(
            "import requests\n\n\ndef wait(url: str) -> None:\n    requests.get(url)\n    {second}\n    requests.put(url)\n\n\ndef local(urls: list[str]) -> None:\n    for url in urls:\n        wait(url)\n"
        )
    };
    let caller = "from app.helper import wait\n\n\ndef run(urls: list[str]) -> None:\n    for url in urls:\n        wait(url)\n";
    let moved = format!("# A comment.\n{querying}");
    let (put, get) = (sending("requests.put(url)"), sending("requests.get(url)"));
    for (name, before, after, withheld) in [
        ("moved_loop", querying, &*moved, 1),
        ("call_of_another_api", &put, &get, 0),
        ("call_of_the_same_api", &get, &put, 0),
    ] {
        let p = Project::new(name);
        p.write("app/__init__.py", "")
            .write("app/helper.py", before);
        for i in 0..10 {
            p.write(&format!("app/m{i}.py"), caller);
        }
        let cache = common::fresh_dir("moved_cache");
        let args = ["check", "--output-format", "concise"];
        let check = || {
            let ((_, stdout, stderr), way) = p.heki_incrementally(&cache, &args);
            assert_eq!(stdout.lines().count(), 1 - withheld, "{name}: {stdout}");
            let note = stderr.contains("Not shown: 1 heuristic report(s)");
            assert_eq!(note, withheld == 1, "{name}: {stderr}");
            way
        };
        check();
        p.write("app/helper.py", after);
        let way = check();
        let kept = way.starts_with("warm (1 file ");
        assert!(kept || name != "moved_loop", "{name}: {way}");
        let _ = std::fs::remove_dir_all(&cache);
    }
}

/// Twelve modules with a loop each: the whole run shows the first one's report.
fn a_loop_per_module(name: &str) -> Project {
    let p = project(name, &[]);
    for i in 0..12 {
        p.write(&format!("app/m{i:02}.py"), &loops(1, MAYBE_FETCH));
    }
    p
}

#[test]
fn a_run_over_what_changed_shows_a_loop_the_whole_run_folds() {
    let p = a_loop_per_module("loop_fold_touched");
    let all = shown(&p, &[]);
    assert_eq!(all.len(), 1, "{all:#?}");
    assert!(all[0].starts_with("app/m00.py:"), "{all:#?}");
    let one = |args: &[&str]| {
        let lines = shown(&p, args);
        assert_eq!(lines.len(), 1, "{args:?}: {lines:#?}");
        assert!(lines[0].starts_with("app/m07.py:"), "{lines:#?}");
        assert!(!lines[0].contains("more calls in loops"), "{lines:#?}");
    };
    one(&["--touched", "app/m07.py"]);
    // A change of the helper reaches every loop: they fold as in the whole run.
    assert_eq!(shown(&p, &["--touched", "app/net.py"]), all);

    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&p.dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    };
    let introduced = p.read("app/m07.py");
    p.write("app/m07.py", &introduced.replace(MAYBE_FETCH, "pass"));
    git(&["init"]);
    git(&["add", "-A"]);
    git(&["commit", "-m", "start"]);
    p.write("app/m07.py", &introduced);
    one(&["--since", "HEAD"]);
}

#[test]
fn the_counts_of_the_other_commands_take_a_folded_group_once() {
    let p = a_loop_per_module("loop_fold_commands");
    // The note of a run that withholds heuristic reports.
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("Not shown: 1 heuristic report(s)"),
        "{stderr}"
    );
    // The advice.
    let (_, stdout, stderr) = p.heki(&["recommend", "--output-format", "json"]);
    let advice: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    assert_eq!(advice["reports_now"]["withheld_heuristic"], 1, "{stdout}");
    // The watch and the prompt.
    let watched = common::heki_command()
        .args(["check", "--heuristic", "--watch", "--output-format", "json"])
        .current_dir(&p.dir)
        .env("HEKI_WATCH_MAX_RUNS", "0")
        .output()
        .unwrap();
    let watched: Vec<Value> = serde_json::from_slice(&watched.stdout).unwrap();
    assert_eq!(watched.len(), 1, "{watched:#?}");
    let message = watched[0]["message"].as_str().unwrap();
    assert!(message.ends_with(&more(11, "requests.get")), "{message}");
    let (_, stdout, _) = p.check(&["--generate-prompt"]);
    assert_eq!(stdout.matches("EFF102 [warning").count(), 1, "{stdout}");
}

#[test]
fn the_server_folds_loops_within_a_file() {
    let config = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nheuristic = true\n";
    let p = a_loop_per_module("loop_fold_lsp");
    p.write("pyproject.toml", config)
        .write("app/many.py", &loops(11, MAYBE_FETCH));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    let mut messages = |rel: &str| -> Vec<String> {
        lsp.open(&uri_in(&p.dir, rel), &p.read(rel));
        lsp.diagnostics(&uri_in(&p.dir, rel), |diags| !diags.is_empty())
            .iter()
            .map(|d| d["message"].as_str().unwrap().to_owned())
            .collect()
    };
    // `heki check` shows one report for the 23 loops; each file here shows its own.
    let own = messages("app/m07.py");
    assert_eq!(own.len(), 1, "{own:#?}");
    assert!(!own[0].contains("more calls in loops"), "{own:#?}");
    let many = messages("app/many.py");
    assert_eq!(many.len(), 1, "{many:#?}");
    assert!(many[0].contains(&more(10, "requests.get")), "{many:#?}");
}
