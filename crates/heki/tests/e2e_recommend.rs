//! `heki recommend` (experimental) end to end: the counts it takes from the analysis `heki check`
//! runs, the files the paths leave out, the baseline, the configuration file it writes for, its
//! JSON object against the published schema, and that it writes nothing.

mod common;

use common::{Project, schema};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const USERS: &str = "\
import requests

def fetch_name(user_id: int) -> str:
    return requests.get(f\"https://api.example.com/users/{user_id}\", timeout=5).text

def load_user(user_id: int) -> dict[str, str]:
    return {\"id\": str(user_id), \"name\": fetch_name(user_id)}

def maybe_load(user_id: int, fresh: bool) -> dict[str, str]:
    if fresh:
        return load_user(user_id)
    return {\"id\": str(user_id)}
";

const API: &str = "\
from app.users import load_user, maybe_load

async def get_user(user_id: int) -> dict[str, str]:
    return load_user(user_id)

async def get_cached(user_id: int, fresh: bool) -> dict[str, str]:
    return maybe_load(user_id, fresh)

async def get_rows(rows):
    from app.lists import collect
    return collect(rows)
";

/// `OPT101` exact once, and heuristic once (the rewrite of a list the loop body hands to a call
/// is not proven); `OPT110` heuristic once: the reports of two opt-in rules.
const LISTS: &str = "\
def collect(rows):
    acc = []
    for row in rows:
        acc = acc + [row]
    return acc

def known_names(names, source):
    known = list(source)
    found = []
    for name in names:
        if name in known:
            found.append(name)
    return found

def logged_names(names, source, log):
    found = []
    for name in names:
        log(found)
        found = found + [name]
    return found
";

/// A project with an exact `EFF101` and `OPT101` report, a heuristic `EFF101`, `OPT101`, and
/// `OPT110` report, and four test files. `OPT110` is opt-in.
fn shop(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/users.py", USERS)
        .write("app/api.py", API)
        .write("app/lists.py", LISTS);
    for t in ["a", "b", "c", "d"] {
        p.write(
            &format!("tests/test_{t}.py"),
            &format!("def test_{t}():\n    pass\n"),
        );
    }
    p
}

/// `heki recommend --output-format json <args>`, with its exit code.
fn recommend_json(p: &Project, args: &[&str]) -> (i32, Value, String) {
    let mut all = vec!["recommend", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, out, err) = p.heki(&all);
    let value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (code, value, err)
}

/// The notes on what makes `heki check` fail: `failing` reports shown now fail it, `passing`
/// do not.
fn exit_notes(failing: usize, passing: usize) -> Vec<String> {
    vec![
        format!(
            "heki check fails on {failing} report(s) shown now (exit code 1): a Ratchet baseline \
             records them, so that it fails only on new ones (`heki check --baseline \
             heki-baseline.toml --update-baseline`, then `baseline = \"heki-baseline.toml\"` in \
             the configuration)."
        ),
        format!(
            "heki check does not fail on {passing} report(s) shown now: warnings. `fail-on = \
             \"warning\"` in the lint settings makes them fail it."
        ),
    ]
}

/// The diagnostics `heki check --output-format json <args>` prints.
fn checked(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["check", "--output-format", "json"];
    all.extend_from_slice(args);
    let (_, out, err) = p.heki(&all);
    serde_json::from_str::<Vec<Value>>(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"))
}

fn assert_follows_the_schema(report: &Value) {
    // Read once: the tests run in parallel, and each `Project::new` of one name removes the
    // directory another test may be running heki in.
    static PUBLISHED: OnceLock<Value> = OnceLock::new();
    let published = PUBLISHED.get_or_init(|| {
        let (code, out, _) =
            Project::new("recommend_schema").heki(&["recommend", "--output-format-json-schema"]);
        assert_eq!(code, 0);
        serde_json::from_str(&out).unwrap()
    });
    assert_eq!(published["$id"], report["$schema"]);
    let errors = schema::errors(published, report);
    assert!(errors.is_empty(), "{errors:#?}\n{report:#}");
}

/// `HEKI_TIMING` prints the time of each phase of `heki recommend` and `heki init` on stderr, the
/// analysis a phase runs indented under it, and leaves the output as it is.
#[test]
fn heki_timing_prints_the_time_of_each_phase_of_the_advice() {
    let p = Project::new("recommend_timing");
    p.write("app/__init__.py", "")
        .write("app/users.py", USERS)
        .write("app/api.py", API)
        .write("app/lists.py", LISTS);
    for args in [
        &["recommend", "--all"][..],
        &["init", "--dry-run", "--yes", "--contracts", "high"],
    ] {
        let run = |timing: &str| {
            let mut cmd = common::heki_command();
            cmd.args(args)
                .current_dir(&p.dir)
                .env("HEKI_TIMING", timing);
            let out = cmd.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            (
                String::from_utf8(out.stdout).unwrap(),
                String::from_utf8(out.stderr).unwrap(),
            )
        };
        let (stdout, stderr) = run("1");
        let (plain, plain_stderr) = run("");
        assert_eq!(stdout, plain);
        let (timed, messages): (Vec<&str>, Vec<&str>) =
            (stderr.lines()).partition(|l| l.starts_with("heki timing: "));
        assert_eq!(messages, plain_stderr.lines().collect::<Vec<_>>());
        let phases: Vec<&str> = (timed.iter())
            .map(|l| l["heki timing: ".len()..].split(" wall ").next().unwrap())
            .map(str::trim_end)
            .collect();
        assert_eq!(phases[0], args[0], "{stderr}");
        let trial = phases
            .iter()
            .position(|p| *p == "  Checking contract candidates");
        let trial = trial.expect("the contract trial");
        assert_eq!(phases[trial + 1], "    summaries", "{stderr}");
        assert_eq!(phases.last(), Some(&"  Writing the report"), "{stderr}");
    }
    // Without the advice, `heki init` runs `heki check` for the baseline.
    let mut cmd = common::heki_command();
    cmd.args(["init", "--dry-run", "--yes", "--no-recommend"])
        .current_dir(&p.dir)
        .env("HEKI_TIMING", "1");
    let stderr = String::from_utf8(cmd.output().unwrap().stderr).unwrap();
    assert!(stderr.contains("\nheki timing:   rules "), "{stderr}");
}

#[test]
fn reports_now_are_what_heki_check_shows_and_withholds() {
    let p = shop("recommend_now");
    let (code, out, err) = p.heki(&["recommend", "--all"]);
    assert_eq!((code, err.as_str()), (0, ""));
    // The sections of what keeps reports heuristic and what heki cannot see have tests of their
    // own.
    let mut rest = out.clone();
    for header in [
        "\nWhy some reports are heuristic\n",
        "\nCode heki cannot see into (no report either way)\n",
    ] {
        let (before, section) = rest.split_once(header).unwrap_or_else(|| panic!("{out}"));
        let after = section.split_once("\n\n").unwrap().1;
        rest = format!("{before}\n{after}");
    }
    assert_eq!(
        rest,
        "heki recommend (experimental) on .: 8 file(s), 21 function(s)\n\
         \n\
         Reports now  2 shown (2 exact, 0 heuristic), 2 heuristic withheld\n\
         \n\
         Read-only parameters\n\
         \x20 No read-only parameter to suggest a type for here.\n\
         \n\
         Rules to turn on\n\
         \x20 rule    reports  exact  consequence  right about the code (published)  real harm  \
         block\n\
         \x20 EFF101        1      0  bug          88% (72-94%), n=60, 2026-12-04    54%        \
         yes (on now: naming it adds its heuristic reports)\n\
         \x20 OPT101        1      0  slowdown     100% (21-100%), n=1, 2026-12-04   0%         \
         no: slower code, not a bug (on now: naming it adds its heuristic reports)\n\
         \x20 OPT110        1      0  slowdown     100% (93-100%), n=50, 2026-12-04  32%        \
         no: slower code, not a bug\n\
         \x20 see the 3 report(s): heki check --extend-select EFF101,OPT101,OPT110\n\
         \x20 No reports here: 36 rule(s); exact: EFF105, MUT101, OPT103, \
         OPT111, OPT113, OPT120, OPT121, OPT130; heuristic: DATA102, DATA103, DATA104, DATA105, \
         EFF106, EFF107, EFF110, EFF115, EFF118, EFF119, EFF121, EFF124, EFF125, EFF126, IMP101, \
         IMP104, IMP105, IMP106, IMP302, MUT106, MUT107, MUT108, MUT113, MUT115, MUT118, MUT120, \
         MUT121, OPT112\n\
         \x20 Not suggested, right about the code in under 70% of their measured reports: \
         EFF112, EFF114, EFF117, MUT111, MUT112\n\
         \x20 MUT103: it compares with a saved summary snapshot: run `heki snapshot --write`, then \
         select it.\n\
         \x20 IMP107: it compares with a saved summary snapshot: run `heki snapshot --write`, then \
         select it.\n\
         \n\
         Rules the code already follows (contract candidates)\n\
         \x20 effect-boundaries  app.lists  medium\n\
         \x20   3 function(s) in 1 module(s) reach no blocking call heki sees; called from 1 other \
         module(s); 1 reach code heki \
         does not see (app.lists.logged_names)\n\
         \x20   trial: EFF201 0\n\
         \x20 For every block, accesses inside code heki cannot follow (unresolved calls, \
         libraries without a catalog) are not seen.\n\
         \n\
         Import walls (from the package structure)\n\
         \x20 None: the imports of t show no package that only the top of the project uses, \
         none that the rest builds on, no private modules that stay inside their packages, and no \
         test package the program leaves alone. Declare the walls you intend: \
         https://heki.koxudaxi.dev/adoption/#a-layered-application\n\
         \n\
         Notes\n\
         \x20 - heki check fails on 1 report(s) shown now (exit code 1): a Ratchet baseline \
         records them, so that it fails only on new ones (`heki check --baseline \
         heki-baseline.toml --update-baseline`, then `baseline = \"heki-baseline.toml\"` in the \
         configuration).\n\
         \x20 - heki check does not fail on 1 report(s) shown now: warnings. `fail-on = \
         \"warning\"` in the lint settings makes them fail it.\n\
         \x20 - the contract candidates are invariants the code keeps today, not architectural \
         intent: adopt only the boundaries you intend to keep. Each table sets a `message` that \
         says what it keeps and how to fix a crossing, which you may reword, and its reports \
         fail `heki check`. Consider a CODEOWNERS-protected heki.toml, and put the legacy \
         violations of a stricter wall in a Ratchet baseline, not in an allowed list.\n\
         \n\
         pyproject.toml: keys to add or change\n\
         \x20 [tool.heki.lint]\n\
         \x20 extend-select = [\"EFF101\"]  # adds the heuristic reports of EFF101 (on already)\n\
         \n\
         \x20 [[tool.heki.effect-boundaries]]\n\
         \x20 name = \"app.lists without blocking calls\"\n\
         \x20 scopes = [\"app.lists\"]\n\
         \x20 forbid = [\"blocking\"]\n\
         \x20 message = \"no function here reaches a blocking call: await an async client or move \
         the call out of these modules, or ask a maintainer to change this contract\"\n"
    );
    let (_, _, note) = p.heki(&["check"]);
    assert!(
        note.contains("Not shown: 2 heuristic report(s), which may be wrong about the code (`--heuristic` lists them).\n"),
        "{note}"
    );
    // The same counts as `heki check` for every selection, also with `lint.heuristic`.
    for args in [
        &[][..],
        &["--heuristic"],
        &["--select", "EFF101"],
        &["--ignore", "EFF101"],
        &["--extend-select", "OPT110"],
    ] {
        let (code, report, _) = recommend_json(&p, args);
        assert_eq!(code, 0);
        let now = &report["reports_now"];
        let shown = checked(&p, args);
        let exact = shown.iter().filter(|d| d["certainty"] == "exact").count();
        let failing = (shown.iter())
            .filter(|d| d["certainty"] == "exact" && d["severity"] == "error")
            .count();
        assert_eq!(
            (
                &now["shown"],
                &now["exact"],
                &now["heuristic"],
                &now["failing"]
            ),
            (
                &json!(shown.len()),
                &json!(exact),
                &json!(shown.len() - exact),
                &json!(failing)
            ),
            "{args:?}"
        );
        // The reports that fail the run are those that make `heki check` exit with 1.
        let (check_code, _, _) = p.heki(&[&["check"][..], args].concat());
        assert_eq!(check_code, i32::from(failing > 0), "{args:?}");
        assert_follows_the_schema(&report);
    }
    let (_, heuristic, _) = recommend_json(&p, &["--heuristic"]);
    assert_eq!(
        heuristic["reports_now"],
        json!({"shown": 4, "exact": 2, "heuristic": 2, "withheld_heuristic": 0,
               "heuristic_rules_off": 0, "baseline": null, "failing": 1})
    );
    // Naming the exact rule shows its heuristic report; `EFF101`'s, not named, stays withheld.
    let (_, named, _) = recommend_json(&p, &["--extend-select", "OPT101"]);
    assert_eq!(
        (
            &named["reports_now"]["withheld_heuristic"],
            &named["reports_now"]["heuristic"]
        ),
        (&json!(1), &json!(1))
    );
    // An inline suppression counts as in `heki check`.
    p.write(
        "app/api.py",
        &API.replace(
            "    return load_user(user_id)",
            "    return load_user(user_id)  # heki: ignore[EFF101]",
        ),
    );
    let (_, suppressed, _) = recommend_json(&p, &[]);
    assert_eq!(suppressed["reports_now"]["shown"], json!(1));
    let left = checked(&p, &[]);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0]["rule_code"], "OPT101");
}

#[test]
fn the_json_object_names_the_project_and_its_run() {
    let p = shop("recommend_json");
    let (code, report, _) = recommend_json(&p, &[]);
    assert_eq!(code, 0);
    assert_eq!(
        (&report["kind"], &report["version"], &report["heki"]),
        (
            &json!("heki-recommend"),
            &json!(4),
            &json!(env!("CARGO_PKG_VERSION"))
        )
    );
    assert_eq!(
        (
            &report["root"],
            &report["config_file"],
            &report["table_prefix"]
        ),
        (&json!("."), &json!("pyproject.toml"), &json!("tool.heki"))
    );
    assert_eq!(
        report["analyzed"],
        json!({"files": 8, "functions": 21, "errors": [], "paths": ["."],
               "left_out": {"python_files": 0, "files": [], "truncated": false}})
    );
    // The contract trial and the verification run with the block: `app/lists.py` keeps an
    // effect boundary.
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "contract-trial"},
               {"label": "verification"}])
    );
    assert_eq!(
        (&report["notes"], &report["config"], &report["config_toml"]),
        (
            &json!([exit_notes(1, 1), vec![common::recommend_candidates_note()]].concat()),
            &json!({"lint": {"extend-select": ["EFF101"]},
                    "effect-boundaries": [{"name": "app.lists without blocking calls",
                                           "scopes": ["app.lists"], "forbid": ["blocking"],
                                           "message": common::RECOMMEND_BLOCKING_MESSAGE}]}),
            &json!(format!(
                "[tool.heki.lint]\nextend-select = [\"EFF101\"]  # adds the heuristic reports of EFF101 (on already)\n\n\
                 [[tool.heki.effect-boundaries]]\nname = \"app.lists without blocking calls\"\n\
                 scopes = [\"app.lists\"]\nforbid = [\"blocking\"]\nmessage = \"{}\"\n",
                common::RECOMMEND_BLOCKING_MESSAGE
            ))
        )
    );
    for (args, options) in [
        (&["recommend"][..], &[][..]),
        (&["recommend", "--all"], &["--all"]),
    ] {
        let (_, text, _) = p.heki(args);
        assert_eq!(recommend_json(&p, options).1["content"], json!(text));
    }
    // Without a contract or rule to add, the discovery run is the only one.
    let (_, ignoring, _) = recommend_json(&p, &["--heuristic", "--ignore", "EFF201"]);
    assert_eq!(ignoring["runs"], json!([{"label": "discovery"}]));
    let mut notes = exit_notes(1, 3);
    notes.push(
        "the configuration ignores EFF201, so no effect-boundaries contract is proposed".to_owned(),
    );
    assert_eq!(
        (&ignoring["config"], &ignoring["notes"]),
        (&json!({}), &json!(notes))
    );
}

/// With `fail-on = "warning"` set, the tables are the same, as a contract's reports fail the run
/// at either setting, and the note on the contract candidates says the same.
#[test]
fn the_candidates_note_and_the_tables_are_the_same_at_any_fail_on() {
    let p = shop("recommend_candidates_note_fail_on");
    p.write("heki.toml", "[lint]\nfail-on = \"warning\"\n");
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(
        report["contracts"].as_array().map(Vec::len),
        Some(1),
        "{report:#}"
    );
    // `fail` is left at its default, `true`.
    assert_eq!(report["config"]["effect-boundaries"][0].get("fail"), None);
    let notes = report["notes"].as_array().unwrap();
    assert!(
        notes.contains(&json!(common::recommend_candidates_note())),
        "{notes:?}"
    );
    assert_eq!(notes.len(), 2, "{notes:?}");
}

#[test]
fn paths_narrower_than_the_root_leave_files_out_with_a_note() {
    let p = shop("recommend_left_out");
    let (code, out, _) = p.heki(&["recommend", "--all", "app"]);
    assert_eq!(code, 0);
    assert!(
        out.contains(
            "\nNotes\n  - 4 Python file(s) below the project root were not analyzed \
             (tests/test_a.py, tests/test_b.py, tests/test_c.py, ...): heki takes the analyzed \
             files as the whole project, so what it says about callers, readers, and writers \
             holds for those files only.\n"
        ),
        "{out}"
    );
    let (_, report, _) = recommend_json(&p, &["app"]);
    assert_eq!(
        report["analyzed"]["left_out"],
        json!({"python_files": 4, "truncated": false, "files": [
            "tests/test_a.py", "tests/test_b.py", "tests/test_c.py", "tests/test_d.py"]})
    );
    assert_eq!(report["analyzed"]["paths"], json!(["app"]));
    // Files `exclude` leaves out are not part of the project either way.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nextend-exclude = [\"tests\"]\n",
    );
    let (_, excluded, _) = recommend_json(&p, &["app"]);
    assert_eq!(excluded["analyzed"]["left_out"]["python_files"], json!(0));
    assert_follows_the_schema(&report);
}

#[test]
fn a_baseline_splits_the_reports_into_allowed_and_regressions() {
    let p = shop("recommend_baseline");
    let baseline = ["--extend-select", "OPT101", "--baseline", "b.toml"];
    let (code, _, err) = p.heki(&[&["check"][..], &baseline, &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{err}");
    p.write(
        "app/api.py",
        &format!("{API}\nasync def get_again(user_id: int) -> dict[str, str]:\n    return load_user(user_id)\n"),
    );
    let (_, report, _) = recommend_json(&p, &baseline);
    let regressions = checked(&p, &baseline).len();
    // The new function's report is a regression; the three recorded ones are allowed.
    assert_eq!(
        report["reports_now"]["baseline"],
        json!({"allowed": 3, "regressions": regressions})
    );
    assert_eq!(regressions, 1);
    // The regression is an exact error: `heki check` fails on it, and on nothing else, so no
    // note proposes a baseline or `fail-on`.
    assert_eq!(report["reports_now"]["failing"], json!(1));
    assert_eq!(p.heki(&[&["check"][..], &baseline].concat()).0, 1);
    assert!(
        (report["notes"].as_array().unwrap().iter())
            .all(|note| !note.as_str().unwrap().starts_with("heki check")),
        "{report:#}"
    );
    assert_follows_the_schema(&report);
    // The baseline of the configuration, relative to the project root.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"b.toml\"\n\n[tool.heki.lint]\n\
         extend-select = [\"OPT101\"]\n",
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains("\n  with the baseline: 3 allowed, 1 regression(s)\n"),
        "{out}"
    );
}

/// A file that does not parse is named on stderr by its `invalid-syntax` report, as `heki check`
/// prints it, and the advice is on the other files, with exit code 0 as without that file.
#[test]
fn a_file_that_does_not_parse_is_named_by_its_report_after_the_advice() {
    let p = shop("recommend_errors");
    p.write("app/broken.py", "def f(:\n");
    let (code, out, err) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        out.starts_with("heki recommend (experimental) on .: 8 file(s)"),
        "{out}"
    );
    assert!(
        err.ends_with("app/broken.py:1:7: invalid-syntax [error] syntax error: Expected a parameter or the end of the parameter list (2 error(s))\n  |\n1 | def f(:\n  |       ^\n  = help: fix the syntax error\n\n")
            && !err.lines().any(|l| l.starts_with("error: ")),
        "{err}"
    );
    let (code, report, _) = recommend_json(&p, &[]);
    assert_eq!(code, 0);
    let errors = report["analyzed"]["errors"].as_array().unwrap();
    assert!(
        errors.len() == 1
            && errors[0]
                .as_str()
                .unwrap()
                .starts_with("app/broken.py:1:7: "),
        "{errors:?}"
    );
    assert_follows_the_schema(&report);
    // A file that does not parse was analyzed as far as heki can: it is not left out.
    let (_, narrower, _) = recommend_json(&p, &["app"]);
    assert_eq!(
        narrower["analyzed"]["left_out"]["files"],
        json!([
            "tests/test_a.py",
            "tests/test_b.py",
            "tests/test_c.py",
            "tests/test_d.py"
        ])
    );
    // A configuration error is an error of the command.
    p.write("pyproject.toml", "[tool.heki]\nnope = 1\n");
    let (code, out, err) = p.heki(&["recommend", "--all"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(
        err.starts_with("error: pyproject.toml:2:1: unknown key `nope` in [tool.heki]\n"),
        "{err}"
    );
}

#[test]
fn the_configuration_file_decides_where_the_keys_go() {
    let p = shop("recommend_config_file");
    std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
    p.write(
        "heki.toml",
        "[lint]\nextend-select = [\"EFF105\"]\nheuristic = true\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(
        (&report["config_file"], &report["table_prefix"]),
        (&json!("heki.toml"), &json!(""))
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.ends_with(&format!(
            "\nheki.toml: keys to add or change\n  [[effect-boundaries]]\n  name = \"app.lists \
             without blocking calls\"\n  scopes = [\"app.lists\"]\n  forbid = [\"blocking\"]\n  \
             message = \"{}\"\n",
            common::RECOMMEND_BLOCKING_MESSAGE
        )),
        "{out}"
    );
    p.write("other.toml", "[lint]\n");
    let (_, other, _) = recommend_json(&p, &["--config", "other.toml"]);
    assert_eq!(
        (&other["config_file"], &other["table_prefix"]),
        (&json!("other.toml"), &json!(""))
    );
    // Without a configuration file, the keys would go into a new `pyproject.toml`.
    std::fs::remove_file(p.dir.join("heki.toml")).unwrap();
    let (_, none, _) = recommend_json(&p, &[]);
    assert_eq!(
        (&none["config_file"], &none["table_prefix"]),
        (&Value::Null, &json!("tool.heki"))
    );
    let keys = none["config_toml"].as_str().unwrap();
    assert!(
        keys.contains("\n[[tool.heki.effect-boundaries]]\n"),
        "{keys}"
    );
    let content = none["content"].as_str().unwrap();
    assert!(
        content.contains("\npyproject.toml: keys to add or change\n  [tool.heki.lint]\n")
            && !content.contains("effect-boundaries"),
        "{none}"
    );
    assert_follows_the_schema(&none);
}

/// Every file of the project with its text.
fn tree(p: &Project) -> BTreeMap<String, String> {
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut BTreeMap<String, String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
            } else {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                out.insert(rel, std::fs::read_to_string(&path).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&p.dir, &p.dir, &mut out);
    out
}

#[test]
fn it_writes_nothing_and_prints_the_same_report_on_every_run() {
    let p = shop("recommend_determinism");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nextend-select = [\"MUT103\"]\n",
    );
    let before = tree(&p);
    let (code, first, err) = p.heki(&["recommend", "--output-format", "json"]);
    assert_eq!(code, 0);
    // `MUT103` compares with a snapshot, as in `heki check`.
    assert!(
        err.starts_with("warning: `MUT103` is enabled but ")
            && err.contains("run `heki snapshot --write` first"),
        "{err}"
    );
    let (_, second, _) = p.heki(&["recommend", "--output-format", "json"]);
    let one_thread = common::heki_command()
        .args(["recommend", "--output-format", "json"])
        .env("RAYON_NUM_THREADS", "1")
        .current_dir(&p.dir)
        .output()
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first, String::from_utf8(one_thread.stdout).unwrap());
    assert_eq!(tree(&p), before);
}

#[test]
fn the_command_says_it_is_experimental() {
    let (code, out, _) = Project::new("recommend_help").heki(&["recommend", "--help"]);
    assert_eq!(code, 0);
    assert!(
        out.starts_with("Experimental: advice on the configuration"),
        "{out}"
    );
}

#[test]
fn reports_sharing_a_root_cause_count_once_as_heki_check_prints_them() {
    let p = shop("recommend_folded");
    let handlers: String = (0..12)
        .map(|i| format!("async def handler_{i}(user_id: int) -> dict[str, str]:\n    return load_user(user_id)\n\n"))
        .collect();
    p.write(
        "app/many.py",
        &format!("from app.users import load_user\n\n{handlers}"),
    );
    let shown = checked(&p, &[]);
    let eff101 = shown.iter().filter(|d| d["rule_code"] == "EFF101").count();
    assert_eq!(
        eff101, 1,
        "the 13 call sites fold into one report: {shown:#?}"
    );
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(report["reports_now"]["shown"], json!(shown.len()));
    // With a baseline, the regressions fold as `heki check` prints them.
    p.write("app/many.py", "");
    let baseline = ["--extend-select", "OPT101", "--baseline", "b.toml"];
    let (code, _, err) = p.heki(&[&["check"][..], &baseline, &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{err}");
    p.write(
        "app/many.py",
        &format!("from app.users import load_user\n\n{handlers}"),
    );
    let (_, report, _) = recommend_json(&p, &baseline);
    let regressions = checked(&p, &baseline);
    assert_eq!(
        report["reports_now"]["baseline"],
        json!({"allowed": 3, "regressions": regressions.len()})
    );
    assert_eq!(regressions.len(), 1, "{regressions:#?}");
}

// Unix only: the directory is made unreadable with permission bits; on Windows that takes an
// access control list, which std cannot set.
#[cfg(unix)]
#[test]
fn a_directory_the_count_cannot_read_leaves_it_a_lower_bound() {
    use std::os::unix::fs::PermissionsExt;
    let p = shop("recommend_left_out_unreadable");
    p.write("locked/l.py", "");
    let locked = p.dir.join("locked");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let readable = std::fs::read_dir(&locked).is_ok(); // running as root
    let (code, report, _) = recommend_json(&p, &["app"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(code, 0);
    let left_out = &report["analyzed"]["left_out"];
    assert_eq!(left_out["truncated"], json!(!readable));
    assert_eq!(left_out["files"][0], json!("tests/test_a.py"));
}

#[test]
fn the_count_of_files_left_out_stops_at_its_caps() {
    let p = shop("recommend_left_out_caps");
    for i in 0..55 {
        p.write(&format!("tests/test_{i:02}.py"), "");
    }
    let (_, report, _) = recommend_json(&p, &["app"]);
    let left_out = &report["analyzed"]["left_out"];
    assert_eq!(
        (&left_out["python_files"], &left_out["truncated"]),
        (&json!(50), &json!(true))
    );
    assert_eq!(left_out["files"][49], json!("tests/test_49.py"));
    assert!(
        report["notes"][0].as_str().unwrap().starts_with(
            "at least 50 Python file(s) below the project root were not analyzed \
                (tests/test_00.py, tests/test_01.py, tests/test_02.py, ...): "
        ),
        "{report:#}"
    );
    assert_follows_the_schema(&report);
    // The count looks at the first 10,000 entries below the root only.
    let q = shop("recommend_left_out_entries");
    q.write("aa/one.py", "");
    for i in 0..10_000 {
        q.write(&format!("ab/f{i:05}.txt"), "");
    }
    let (_, report, _) = recommend_json(&q, &["app"]);
    assert_eq!(
        report["analyzed"]["left_out"],
        json!({"python_files": 1, "files": ["aa/one.py"], "truncated": true})
    );
}

/// Reports of opt-in rules: `MUT106`, `EFF107`, and `MUT107` (bugs, measured with real harm above
/// 10%), and the experimental `EFF110` (not measured).
const OPT_IN: &str = "\
import asyncio
import threading

lock = threading.Lock()

def total_and_count(rows):
    items = (r for r in rows)
    total = sum(items)
    count = len(list(items))
    return total, count

async def work():
    await asyncio.sleep(1)

async def start():
    task = asyncio.create_task(work())
    await asyncio.sleep(0)

class Point:
    def __init__(self, x):
        self.x = x

    def __hash__(self):
        return hash(self.x)

    def move(self, dx):
        self.x += dx

async def read_line(reader: asyncio.StreamReader):
    return await reader.readline()

async def both(reader: asyncio.StreamReader):
    return await asyncio.gather(read_line(reader), read_line(reader))
";

fn shop_with_opt_in(name: &str) -> Project {
    let p = shop(name);
    p.write("app/opt_in.py", OPT_IN);
    p
}

/// The advice on the rule `code`.
fn rule<'r>(report: &'r Value, code: &str) -> &'r Value {
    report["rules"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["code"] == code)
        .unwrap_or_else(|| panic!("no advice on {code}: {report:#}"))
}

/// Every rule code but `MUT103`, comma-separated: naming them all withholds nothing.
fn every_rule() -> String {
    let (_, out, _) =
        Project::new("recommend_rules").heki(&["rule", "--all", "--output-format", "json"]);
    let rules: Vec<Value> = serde_json::from_str(&out).unwrap();
    rules
        .iter()
        .map(|r| r["code"].as_str().unwrap())
        .filter(|code| *code != "MUT103")
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn rules_worth_enabling_follow_the_policy() {
    let p = shop_with_opt_in("recommend_rules_policy");
    let (code, out, _) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0);
    let section = out
        .split("\nRules to turn on\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .unwrap_or_else(|| panic!("{out}"));
    assert_eq!(
        section,
        "  rule    reports  exact  consequence  right about the code (published)  real harm  block\n\
        \x20 EFF101        1      0  bug          88% (72-94%), n=60, 2026-12-04    54%        yes (on now: naming it adds its heuristic reports)\n\
        \x20 EFF107        1      -  bug          77% (50-92%), n=13, 2026-12-04    46%        yes\n\
        \x20 MUT106        1      -  bug          87% (62-96%), n=15, 2026-12-04    27%        yes\n\
        \x20 MUT107        1      -  bug          98% (90-100%), n=50, 2026-12-04   36%        yes\n\
        \x20 OPT101        1      0  slowdown     100% (21-100%), n=1, 2026-12-04   0%         no: slower code, not a bug (on now: naming it adds its heuristic reports)\n\
        \x20 OPT110        1      0  slowdown     100% (93-100%), n=50, 2026-12-04  32%        no: slower code, not a bug\n\
        \x20 Optional (experimental, never in the block)\n\
        \x20 EFF110        1      -  bug          not measured                      -          no: experimental\n\
        \x20 see the 7 report(s): heki check --extend-select EFF101,EFF107,MUT106,MUT107,OPT101,OPT110,EFF110\n\
        \x20 No reports here: 32 rule(s); exact: EFF105, MUT101, OPT103, OPT111, \
        OPT113, OPT120, OPT121, OPT130; heuristic: DATA102, DATA103, DATA104, DATA105, EFF106, \
        EFF115, EFF118, EFF119, EFF121, EFF124, EFF125, EFF126, IMP101, IMP104, IMP105, IMP106, \
        IMP302, MUT108, MUT113, MUT115, MUT118, MUT120, MUT121, OPT112\n\
        \x20 Not suggested, right about the code in under 70% of their measured reports: EFF112, \
        EFF114, EFF117, MUT111, MUT112\n\
        \x20 MUT103: it compares with a saved summary snapshot: run `heki snapshot --write`, then \
        select it.\n\
        \x20 IMP107: it compares with a saved summary snapshot: run `heki snapshot --write`, then \
        select it."
    );
    assert!(
        out.contains(
            "\npyproject.toml: keys to add or change\n  [tool.heki.lint]\n  extend-select = \
             [\"EFF101\", \"EFF107\", \"MUT106\", \"MUT107\"]  # adds EFF107, MUT106, MUT107, and the heuristic reports of EFF101 (on already)\n"
        ),
        "{out}"
    );
    let (code, _, err) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 0, "{err}");
    let saved_mut103 = "  MUT103: a snapshot file exists at the project root: select `MUT103` \
                        (`extend-select = [\"MUT103\"]` or `--select MUT103`) to compare if it \
                        records effects, or preserve it before refreshing with `MUT103` enabled.";
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(out.contains(&format!("\n{saved_mut103}\n")), "{out}");
    std::fs::remove_file(p.dir.join(".heki-summary-snapshot.json")).unwrap();
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(
        rule(&report, "EFF107"),
        &json!({"code": "EFF107", "slug": "unretained-async-task", "certainty": "heuristic",
                "activation": "opt-in", "experimental": false, "consequence": "bug",
                "enabled_now": false, "reports": 1, "exact": 0, "heuristic": 1, "baseline": null,
                "measurement": {"rule": "EFF107", "round": 5, "date": "2026-12-04", "sample": 13,
                                "confirmed": 5, "plausible": 1, "benign": 4, "false_claims": 3,
                                "right_percent": 77, "interval_percent": [50, 92],
                                "real_harm_percent": 46},
                "in_block": true, "reason": "a bug, reported here", "caveats": []})
    );
    // A default rule whose heuristic report naming it would add, with its measurement quoted.
    let opt101 = rule(&report, "OPT101");
    assert_eq!(
        (
            &opt101["enabled_now"],
            &opt101["reports"],
            &opt101["exact"],
            &opt101["heuristic"]
        ),
        (&json!(true), &json!(1), &json!(0), &json!(1))
    );
    assert_eq!(
        opt101["measurement"],
        json!({"rule": "OPT101", "round": 5, "date": "2026-12-04", "sample": 1, "confirmed": 0,
               "plausible": 0, "benign": 1, "false_claims": 0, "right_percent": 100,
               "interval_percent": [21, 100], "real_harm_percent": 0})
    );
    // An opt-in exact rule: every report naming it would add.
    let opt110 = rule(&report, "OPT110");
    assert_eq!(
        (
            &opt110["activation"],
            &opt110["enabled_now"],
            &opt110["reports"],
            &opt110["exact"],
            &opt110["in_block"],
            &opt110["reason"]
        ),
        (
            &json!("opt-in"),
            &json!(false),
            &json!(1),
            &json!(0),
            &json!(false),
            &json!("slower code, not a bug")
        )
    );
    assert_eq!(rule(&report, "MUT103")["reports"], Value::Null);
    assert_eq!(
        report["config"]["lint"],
        json!({"extend-select": ["EFF101", "EFF107", "MUT106", "MUT107"]})
    );
    // Rules the current selection runs in full, and contract rules, are not listed.
    for code in ["EFF103", "MUT114", "MUT201", "EFF201"] {
        assert!(
            report["rules"]
                .as_array()
                .unwrap()
                .iter()
                .all(|r| r["code"] != code),
            "{code}"
        );
    }
    assert_follows_the_schema(&report);
    // A rule the configuration ignores stays out.
    let (_, ignoring, _) = recommend_json(&p, &["--ignore", "MUT106"]);
    let mut106 = rule(&ignoring, "MUT106");
    assert_eq!(
        (&mut106["in_block"], &mut106["reason"]),
        (&json!(false), &json!("the configuration ignores it"))
    );
    assert_eq!(
        ignoring["config"]["lint"],
        json!({"extend-select": ["EFF101", "EFF107", "MUT107"]})
    );
    // A selected `MUT103` is not advice.
    let (_, selected, _) = recommend_json(&p, &["--extend-select", "MUT103"]);
    assert!(
        selected["rules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["code"] != "MUT103")
    );
}

/// The counts are those of `heki check` with the block, for a rule the block turns on and for one
/// that `ALL` or its prefix runs already: `src` in the block changes what both report.
#[test]
fn the_counts_of_a_rule_that_runs_already_are_those_the_block_gives() {
    let project = |name: &str, use_py: &str| {
        let p = Project::new(name);
        p.write("pyproject.toml", "[project]\nname = \"t\"\n")
            .write("backend/shop/__init__.py", "")
            .write(
                "backend/shop/conf.py",
                "DELAY = 0\n\n\ndef rows(n):\n    for i in range(n):\n        yield i\n",
            )
            .write("backend/shop/use.py", use_py);
        p
    };
    let twice = "    a = list(it)\n    return a, list(it)\n";
    let more = format!(
        "from shop.conf import rows\n\n\ndef local(n):\n    it = (i for i in range(n))\n{twice}\n\n\
         def imported(n):\n    it = rows(n)\n{twice}"
    );
    // The wait is for no time once `DELAY` resolves.
    let none = "import time\n\nfrom shop.conf import DELAY\n\n\ndef pause(flag):\n    if flag:\n        time.sleep(DELAY)\n\n\nasync def tick(flag):\n    if flag:\n        pause(flag)\n";
    for (code, source, prefix, promised) in [
        ("MUT106", more.as_str(), "MUT", 2),
        ("EFF101", none, "EFF", 0),
    ] {
        for select in [&[][..], &["--select", "ALL"], &["--select", prefix]] {
            let p = project("counts_of_the_block", source);
            p.write(
                "base.toml",
                "version = 8\nwritten-by = \"0.37.0\"\nentries = []\n",
            );
            let args = [select, &["--baseline", "base.toml"]].concat();
            let (_, report, _) = recommend_json(&p, &args);
            assert_eq!(report["config"]["src"], json!(["backend"]));
            let row = (report["rules"].as_array().unwrap().iter()).find(|r| r["code"] == code);
            let row = row.unwrap_or_else(|| panic!("{select:?}: {report}"));
            assert_eq!(row["reports"], promised, "{select:?}: {row}");
            assert_eq!(
                row["baseline"],
                json!({"allowed": 0, "regressions": promised}),
                "{select:?}: {row}"
            );
            assert_eq!(row["in_block"], promised > 0, "{select:?}: {row}");
            let named = report["config"]["lint"]["extend-select"].as_array();
            let named = named.is_some_and(|codes| codes.contains(&json!(code)));
            assert_eq!(named, promised > 0, "{select:?}: {report}");
            // The keys of the block, applied.
            p.write(
                "heki.toml",
                &format!("src = [\"backend\"]\n\n[lint]\nextend-select = [\"{code}\"]\n"),
            );
            let (_, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
            let found = stdout.lines().filter(|l| l.contains(code)).count();
            assert_eq!(found, promised, "{select:?}: {stdout}");
        }
    }
}

/// The count of withheld reports has the heuristic rules a prefix or `ALL` runs in it.
#[test]
fn the_reports_now_count_what_every_running_rule_withholds() {
    let p = Project::new("withheld_of_every_rule");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n").write(
        "key.py",
        "class Key:\n    def __init__(self, name):\n        self.name = name\n\n    def __hash__(self):\n        return hash(self.name)\n\n    def rename(self, name):\n        self.name = name\n",
    );
    for (select, withheld) in [
        (&[][..], 0),
        (&["--select", "ALL"], 1),
        (&["--select", "MUT"], 1),
        (&["--select", "MUT107"], 0),
        (&["--select", "ALL", "--ignore", "MUT107"], 0),
    ] {
        let (_, report, _) = recommend_json(&p, select);
        let found = &report["reports_now"]["withheld_heuristic"];
        assert_eq!(found, withheld, "{select:?}: {report}");
        assert_eq!(report["version"], 4);
        assert_follows_the_schema(&report);
    }
}

/// `ALL` selects `MUT103` and withholds its reports, which are heuristic: `--all` lists it while
/// it has one to show, as it lists the other rules.
#[test]
fn a_snapshot_rule_that_withholds_a_report_is_advice() {
    let p = Project::new("advice_snapshot_withheld");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"ALL\"]\n",
    )
    .write("api.py", "def add(items, x):\n    return items + [x]\n");
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    let listed = || -> Option<String> {
        let (code, stdout, stderr) = p.heki(&["recommend", "--all"]);
        assert_eq!(code, 0, "{stderr}");
        let line = stdout.lines().find(|l| l.starts_with("  MUT103: "));
        line.map(str::to_owned)
    };
    assert_eq!(listed(), None);
    p.write(
        "api.py",
        "def add(items, x):\n    items.append(x)\n    return items\n",
    );
    assert_eq!(
        listed().as_deref(),
        Some(
            "  MUT103: a snapshot file exists at the project root: select `MUT103` \
             (`extend-select = [\"MUT103\"]` or `--select MUT103`) to compare without overwriting it."
        )
    );
    // Named, it shows the report itself.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"ALL\"]\nextend-select = [\"MUT103\"]\n",
    );
    assert_eq!(listed(), None);
}

/// `MUT118`'s reference report, a bug no measurement covers: the block enables it and says so.
/// `MUT108` is measured with real harm below 10%: the block lists it and does not enable it.
#[test]
fn a_bug_not_measured_enters_the_block_and_a_harmless_one_does_not() {
    let p = shop("recommend_measurement_policy");
    p.write(
        "app/sentinel.py",
        "import copy\nfrom dataclasses import dataclass\n\nMISSING = object()\n\n\n\
         @dataclass\nclass Field:\n    name: str\n    default: object = MISSING\n\n\n\
         class Holder:\n    def __init__(self, field: Field) -> None:\n        self.field = field\n\n\n\
         def has_default(item: Field) -> bool:\n    return item.default is not MISSING\n\n\n\
         def isolated(holder: Holder) -> Holder:\n    return copy.deepcopy(holder)\n",
    )
    .write(
        "app/frozen.py",
        "from dataclasses import dataclass, field\n\n\n@dataclass(frozen=True)\nclass Config:\n    \
         tags: list[str] = field(default_factory=list)\n\n\ndef build(config: Config) -> None:\n    \
         config.tags.append(\"x\")\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let unmeasured = rule(&report, "MUT118");
    assert_eq!(
        (
            &unmeasured["measurement"],
            &unmeasured["in_block"],
            &unmeasured["reason"],
            &unmeasured["caveats"]
        ),
        (
            &Value::Null,
            &json!(true),
            &json!("a bug, reported here"),
            &json!(["not measured"])
        )
    );
    let harmless = rule(&report, "MUT108");
    assert_eq!(
        (
            &harmless["measurement"]["real_harm_percent"],
            &harmless["in_block"],
            &harmless["reason"]
        ),
        (&json!(2), &json!(false), &json!("real harm below 10%"))
    );
    let selected = report["config"]["lint"]["extend-select"]
        .as_array()
        .unwrap();
    assert!(selected.contains(&json!("MUT118")) && !selected.contains(&json!("MUT108")));
}

#[test]
fn the_block_enables_exactly_the_reports_it_promises() {
    for (file, existing) in [
        ("pyproject.toml", "[project]\nname = \"t\"\n"),
        ("heki.toml", "[lint]\nextend-select = [\"EFF105\"]\n"),
    ] {
        let p = shop_with_opt_in("recommend_round_trip");
        if file == "heki.toml" {
            std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
        }
        p.write(file, existing);
        let (_, report, _) = recommend_json(&p, &[]);
        let before = checked(&p, &[]);
        let block = report["config_toml"].as_str().unwrap();
        // The user adds the keys: the array is written whole, so it replaces the line.
        let merged = if existing.contains("extend-select") {
            let line = block
                .lines()
                .find(|l| l.starts_with("extend-select"))
                .unwrap();
            existing.replace("extend-select = [\"EFF105\"]", line)
        } else {
            format!("{existing}\n{block}")
        };
        p.write(file, &merged);
        let after = checked(&p, &[]);
        let promised: Vec<&Value> = report["rules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["in_block"] == true)
            .collect();
        assert!(!promised.is_empty(), "{file}");
        // A rule on by default (`EFF101`) is in the block for its heuristic reports: the block
        // adds them to the exact ones shown already.
        for r in &promised {
            let code = r["code"].as_str().unwrap();
            let count =
                |reports: &[Value]| reports.iter().filter(|d| d["rule_code"] == code).count();
            let added = count(&after) - count(&before);
            assert_eq!(json!(added), r["reports"], "{file}: {code}");
        }
        let added: u64 = promised
            .iter()
            .map(|r| r["reports"].as_u64().unwrap())
            .sum();
        assert_eq!(
            json!(after.len() as u64),
            json!(report["reports_now"]["shown"].as_u64().unwrap() + added),
            "{file}: {merged}"
        );
    }
}

/// The command the text of `heki recommend --all <args>` names under "Rules to turn on".
fn command_shown(p: &Project, args: &[&str]) -> Vec<String> {
    let mut all = vec!["recommend", "--all"];
    all.extend_from_slice(args);
    let (_, out, _) = p.heki(&all);
    let line = (out.lines())
        .find(|l| l.starts_with("  see the "))
        .unwrap_or_else(|| panic!("{out}"));
    let command = line.split_once(": heki ").unwrap().1;
    command.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn the_command_under_the_rules_shows_every_report_they_count() {
    let p = shop_with_opt_in("recommend_rules_command");
    for (args, codes) in [
        (vec![], "EFF101,EFF107,MUT106,MUT107,OPT101,OPT110,EFF110"),
        // The paths given are the command's; a rule the configuration ignores stays out of it,
        // since `ignore` wins over `extend-select`.
        (
            vec!["app", "--ignore", "MUT106"],
            "EFF101,EFF107,MUT107,OPT101,OPT110,EFF110",
        ),
    ] {
        let (_, report, _) = recommend_json(&p, &args);
        let command = command_shown(&p, &args);
        assert_eq!(command.last().unwrap(), codes, "{command:?}");
        if args.is_empty() {
            assert_eq!(command, ["check", "--extend-select", codes]);
        } else {
            assert_eq!(command[..2], ["check", "app"]);
        }
        let named: Vec<&str> = codes.split(',').collect();
        let counted: u64 = (report["rules"].as_array().unwrap().iter())
            .filter(|r| named.contains(&r["code"].as_str().unwrap()))
            .map(|r| r["reports"].as_u64().unwrap())
            .sum();
        assert_eq!(counted, 7 - u64::from(!args.is_empty()));
        // The command carries the options given to `heki recommend`.
        let run: Vec<&str> = command[1..].iter().map(String::as_str).collect();
        let shown = checked(&p, &run);
        assert_eq!(
            shown.len() as u64,
            report["reports_now"]["shown"].as_u64().unwrap() + counted,
            "{run:?}"
        );
    }
    // Analysis options and a file argument: the command shows the reports the whole analysis
    // counted, with the configuration it used.
    let c = shop_with_opt_in("recommend_rules_command_options");
    c.write("custom.toml", "extend-exclude = [\"app/users.py\"]\n")
        .write("pyproject.toml", "[project]\nname = \"t\"\n");
    for args in [
        vec!["--config", "custom.toml"],
        vec!["app/opt_in.py"],
        vec!["app/opt_in.py", "--config", "custom.toml"],
        vec!["--heuristic"],
        vec!["--no-heuristic"],
        vec!["--target-version", "py312"],
    ] {
        let (_, report, _) = recommend_json(&c, &args);
        let command = command_shown(&c, &args);
        // `analyzed.paths` keeps the paths given, as in version 3; the command names the
        // directory analyzed.
        let mut given: Vec<&str> = (args.iter().copied())
            .filter(|a| a.ends_with(".py"))
            .collect();
        if given.is_empty() {
            given.push(".");
        }
        assert_eq!(report["analyzed"]["paths"], json!(given), "{args:?}");
        assert_eq!(command[0], "check");
        assert_eq!(
            command.iter().any(|w| w == "--config"),
            args.contains(&"--config"),
            "{command:?}"
        );
        assert!(!command.iter().any(|w| w.ends_with(".py")), "{command:?}");
        let named: Vec<&str> = command.last().unwrap().split(',').collect();
        let counted: u64 = (report["rules"].as_array().unwrap().iter())
            .filter(|r| named.contains(&r["code"].as_str().unwrap()))
            .map(|r| r["reports"].as_u64().unwrap())
            .sum();
        let run: Vec<&str> = command[1..].iter().map(String::as_str).collect();
        assert_eq!(
            checked(&c, &run).len() as u64,
            report["reports_now"]["shown"].as_u64().unwrap() + counted,
            "{args:?} {run:?}"
        );
    }
    // A path a shell would split is quoted.
    let q = Project::new("recommend_rules_command_quoted");
    q.write("my app/opt_in.py", OPT_IN);
    let (_, out, _) = q.heki(&["recommend", "--all", "my app"]);
    assert!(
        out.contains(": heki check 'my app' --extend-select "),
        "{out}"
    );
}

/// The sections of the text of `--all`, in the order it prints them.
const SECTIONS: &[&str] = &[
    "\nReports now  ",
    "\nRead-only parameters\n",
    "\nRules to turn on\n",
    "\nRules the code already follows (contract candidates)\n",
    "\nWhy some reports are heuristic\n",
    "\nCode heki cannot see into (no report either way)\n",
    "\nNotes\n",
    "\npyproject.toml: keys to add or change\n",
];

#[test]
fn all_prints_every_section() {
    let p = shop_with_opt_in("recommend_section_order");
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let at: Vec<usize> = SECTIONS
        .iter()
        .map(|s| out.find(s).unwrap_or_else(|| panic!("{s:?}: {out}")))
        .collect();
    assert!(at.is_sorted(), "{at:?}: {out}");
    // The default text has none of what explains the counts, and no condition on a library name.
    let (_, screen, _) = p.heki(&["recommend"]);
    for section in [
        "Reports now",
        "contract candidates",
        "Why some reports are heuristic",
        "if it waits",
        "Notes",
    ] {
        assert!(!screen.contains(section), "{section}: {screen}");
    }
    assert!(
        screen.ends_with(
            "\nheki recommend --all shows the evidence, 1 contract(s) on who may write or \
             call what, and the code heki cannot see into.\n"
        ),
        "{screen}"
    );
}

/// `heki recommend <args>`, which exits with 0.
fn screen(p: &Project, args: &[&str]) -> String {
    let (code, out, err) = p.heki(&[&["recommend"], args].concat());
    assert_eq!(code, 0, "{err}");
    out
}

/// The lines of the part `heading` of the default text.
fn part<'t>(screen: &'t str, heading: &str) -> Vec<&'t str> {
    let part = (screen.split("\n\n")).find_map(|p| p.strip_prefix(heading)?.strip_prefix('\n'));
    part.unwrap_or_else(|| panic!("{heading}: {screen}"))
        .lines()
        .collect()
}

#[test]
fn the_default_text_is_one_screen_of_what_to_do() {
    let p = shop("recommend_screen");
    // An ignored rule is not offered, though its reports are exact: `ignore` wins.
    assert_eq!(
        screen(&p, &["--ignore", "OPT101"]),
        "heki recommend (experimental) on .: 8 file(s), 21 function(s); the rules of heki check \
         make 1 report(s) now\n\
         \n\
         Rules to turn on\n\
         \x20 EFF101     1 report(s),   0 exact  bug        async-blocking-call\n\
         \x20 heki check --ignore OPT101 --extend-select EFF101 shows them\n\
         \x20 1 more rule(s) have reports here: heki recommend --ignore OPT101 --all\n\
         \n\
         Walls between packages\n\
         \x20 None: the imports of t show no package that only the top of the project uses, none \
         that the rest builds on, no private modules that stay inside their packages, and no test \
         package the program leaves alone\n\
         \n\
         pyproject.toml: keys to add or change\n\
         \x20 [tool.heki.lint]\n\
         \x20 extend-select = [\"EFF101\"]  # adds the heuristic reports of EFF101 (on already)\n\
         \n\
         heki recommend --ignore OPT101 --all shows the evidence, 1 contract(s) on who may write \
         or call what, and the code heki cannot see into.\n"
    );
}

#[test]
fn a_screen_with_nothing_to_do_says_so() {
    let p = Project::new("recommend_screen_none");
    p.write("app.py", "def f():\n    return 1\n");
    let out = screen(&p, &[]);
    assert_eq!(
        part(&out, "Rules to turn on"),
        ["  None: no rule to recommend with these settings"]
    );
    assert!(
        out.ends_with(
            "leaves alone\n\nheki recommend --all shows the evidence, and the code heki cannot \
             see into.\n"
        ),
        "{out}"
    );
    // An ignored rule is not recommended, though heki is sure of what it reports.
    p.write(
        "app.py",
        "import time\n\n\nasync def f():\n    time.sleep(1)\n",
    );
    let out = screen(&p, &["--ignore", "EFF101"]);
    assert_eq!(
        part(&out, "Rules to turn on"),
        ["  None: no rule to recommend with these settings"]
    );
}

/// The follow-up commands carry each option of the run that changes the analysis.
#[test]
fn the_commands_of_the_screen_carry_the_options_of_the_run() {
    let p = Project::new("recommend_screen_options");
    p.write("app.py", "def f():\n    return 1\n");
    for options in [
        &["--discover-python"][..],
        &["--no-discover-python"],
        &["--python", ".venv"],
        &["--heuristic", "--target-version", "py313"],
        &["--only-path=-app", "--only-private"],
    ] {
        let given = options.join(" ");
        let words: BTreeSet<&str> = given.split(' ').collect();
        let out = screen(&p, options);
        let last = out.lines().last().unwrap();
        let (command, _) = last.split_once(" --all shows the evidence").unwrap();
        let carried: BTreeSet<&str> = (command.strip_prefix("heki recommend ").unwrap())
            .split(' ')
            .collect();
        assert_eq!(carried, words, "{last}");
    }
}

/// With `src` among the keys, the rules of the keys are counted through the imports it resolves:
/// the screen names the run that shows them, after the keys, and the others apart.
#[test]
fn the_screen_says_which_counts_take_its_keys() {
    let p = Project::new("recommend_screen_src");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("backend/shop/__init__.py", "")
        .write(
            "backend/shop/conf.py",
            "def rows(n):\n    for i in range(n):\n        yield i\n",
        )
        .write(
            "backend/shop/use.py",
            "from shop.conf import rows\n\n\ndef local(n):\n    it = (i for i in range(n))\n    \
             a = list(it)\n    return a, list(it)\n\n\ndef imported(n):\n    it = rows(n)\n    \
             a = list(it)\n    return a, list(it)\n",
        )
        .write(
            "backend/shop/read.py",
            "async def text(path):\n    with open(path) as f:\n        return f.read()\n",
        );
    let out = screen(&p, &[]);
    let rules = part(&out, "Rules to turn on");
    assert!(
        rules[0].starts_with("  MUT106     2 report(s)") && rules[1].starts_with("  EFF105 "),
        "{out}"
    );
    assert_eq!(
        rules[2..4],
        [
            "  MUT106 counted with the keys below added: heki check then shows them",
            "  heki check --extend-select EFF105 shows them",
        ],
        "{out}"
    );
    let (_, report, _) = recommend_json(&p, &[]);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n{}",
            report["config_toml"].as_str().unwrap()
        ),
    );
    let (_, stdout, _) = p.heki(&["check", "--output-format", "concise"]);
    assert_eq!(stdout.matches(" MUT106 ").count(), 2, "{stdout}");
}

/// Two exact reports on file reads in an `async def` (`EFF105`, slower code) and one on a cached
/// property its class makes stale (`MUT101`, a bug).
const SLOW_AND_STALE: &str = "\
from functools import cached_property


class Basket:
    def __init__(self, price: int) -> None:
        self.price = price

    @cached_property
    def total(self) -> int:
        return self.price + 1

    def reprice(self, price: int) -> int:
        before = self.total
        self.price = price
        return before


async def first() -> str:
    with open(\"a.txt\") as f:
        return f.read()


async def second() -> str:
    with open(\"b.txt\") as f:
        return f.read()
";

#[test]
fn the_screen_puts_bugs_before_slowdowns() {
    let p = Project::new("recommend_screen_order");
    p.write("app.py", SLOW_AND_STALE);
    // The report lists the rule with the most reports first.
    let (_, report, _) = recommend_json(&p, &[]);
    let codes: Vec<&str> = (report["rules"].as_array().unwrap().iter())
        .filter(|r| r["exact"].as_u64().unwrap() > 0)
        .map(|r| r["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes[..2], ["EFF105", "MUT101"]);
    let out = screen(&p, &[]);
    assert_eq!(
        part(&out, "Rules to turn on")[..3],
        [
            "  MUT101     1 report(s),   1 exact  bug        cached-property-stale-mutation",
            "  EFF105     4 report(s),   2 exact  slowdown   async-blocking-fs",
            "  heki check --extend-select MUT101,EFF105 shows them",
        ]
    );
}

#[test]
fn a_baseline_leaves_the_regressions_on_the_screen() {
    let p = Project::new("recommend_screen_baseline");
    p.write("app.py", SLOW_AND_STALE);
    let every = every_rule();
    let record = ["check", "--select", &every, "--baseline", "b.toml"];
    let (code, _, err) = p.heki(&[&record[..], &["--update-baseline"]].concat());
    assert_eq!(code, 0, "{err}");
    p.write(
        "late.py",
        "import time\n\n\nasync def late() -> str:\n    time.sleep(1)\n    with \
         open(\"c.txt\") as f:\n        return f.read()\n",
    );
    let out = screen(&p, &["--baseline", "b.toml"]);
    assert!(
        out.starts_with(
            "heki recommend (experimental) on .: 2 file(s), 9 function(s); the rules of heki check \
             make 1 report(s) now, and the baseline allows 0 more\n"
        ),
        "{out}"
    );
    assert_eq!(
        part(&out, "Rules to turn on")[..3],
        [
            "  MUT101     1 report(s),   1 exact, 0 regression(s)  bug        \
             cached-property-stale-mutation",
            "  EFF105     6 report(s),   3 exact, 2 regression(s)  slowdown   async-blocking-fs",
            "  heki check --baseline b.toml --extend-select MUT101,EFF105 shows the regressions \
             among them",
        ]
    );
}

/// `Order.items` is written by `app.store` alone and read in two other modules.
const OWNED: [(&str, &str); 5] = [
    ("app/__init__.py", ""),
    (
        "app/models.py",
        "class Order:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n",
    ),
    (
        "app/store.py",
        "from app.models import Order\n\n\ndef add(order: Order, item: str) -> None:\n    \
         order.items.append(item)\n",
    ),
    (
        "app/report.py",
        "from app.models import Order\n\n\ndef count(order: Order) -> int:\n    return \
         len(order.items)\n",
    ),
    (
        "app/api.py",
        "from app.models import Order\n\n\ndef first(order: Order) -> str:\n    return \
         order.items[0]\n",
    ),
];

#[test]
fn the_default_text_names_no_ownership_contract() {
    let p = Project::new("recommend_screen_owners");
    for (path, text) in OWNED {
        p.write(path, text);
    }
    // A contract runs whatever the selection lists, so no key selects its rule.
    let args = ["--select", "EFF101"];
    let (_, report, _) = recommend_json(&p, &args);
    let keys = report["config_toml"].as_str().unwrap();
    assert!(
        keys.contains("[[tool.heki.write-owners]]") && !keys.contains("MUT201"),
        "{keys}"
    );
    let contracts = report["contracts"].as_array().unwrap().len();
    let out = screen(&p, &args);
    assert!(
        out.contains(&format!(
            ", {contracts} contract(s) on who may write or call what, "
        )),
        "{out}"
    );
    for word in ["owners", "MUT201", "keys to add", "Order"] {
        assert!(!out.contains(word), "{word}: {out}");
    }
}

/// The JSON object holds the trial of the names heki does not know, which only `--all` prints.
#[test]
fn json_holds_the_trial_without_all() {
    let p = Project::new("recommend_screen_trial");
    p.write("app/__init__.py", "").write("app/pay.py", BLIND);
    let trial = json!({"label": "hypothetical-catalog"});
    for args in [&[][..], &["--all"]] {
        let (_, report, _) = recommend_json(&p, args);
        let runs = report["runs"].as_array().unwrap();
        assert!(runs.contains(&trial), "{args:?}: {runs:?}");
    }
    let phases = |args: &[&str]| {
        let mut command = common::heki_command();
        command.args(args).current_dir(&p.dir);
        common::output(command.env("HEKI_TIMING", "1")).2
    };
    let tried = "  Trying what heki could not see ";
    assert!(phases(&["recommend", "--all"]).contains(tried));
    assert!(!phases(&["recommend"]).contains(tried));
}

/// A rule that is turned on reports the bare `# noqa` comments that hide its reports, too: the
/// counts hold them, once where one comment hides reports of two rules.
#[test]
fn the_counts_of_a_rule_hold_the_comments_it_brings() {
    let p = Project::new("recommend_rules_bring_comments");
    p.write("heki.toml", "[lint]\ninline-suppressions = \"report\"\n");
    p.write(
        "app.py",
        "import time\n\n\nasync def f(delay):\n    time.sleep(delay)\n    time.sleep(delay)  # noqa\n\n\nasync def g(n: int) -> list[object]:\n    out: list[object] = []\n    for i in range(n):\n        out.insert(0, open(\"data.txt\"))  # noqa\n    return out\n",
    );
    assert!(checked(&p, &[]).is_empty());
    let (code, report, err) = recommend_json(&p, &["--all"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(report["reports_now"]["shown"], 0, "{report:#}");
    for (code, exact, heuristic) in [("EFF101", 1, 1), ("EFF105", 1, 0), ("OPT121", 1, 0)] {
        let advice = rule(&report, code);
        let shown = checked(&p, &["--extend-select", code]);
        let is_exact = |d: &&Value| d["certainty"] == "exact";
        assert_eq!(shown.iter().filter(is_exact).count(), exact, "{shown:#?}");
        assert_eq!(shown.len(), exact + heuristic, "{shown:#?}");
        assert_eq!(advice["reports"], exact + heuristic, "{advice:#}");
        assert_eq!(advice["exact"], exact, "{advice:#}");
        assert_eq!(advice["heuristic"], heuristic, "{advice:#}");
    }
    let command = command_shown(&p, &[]);
    let args: Vec<&str> = command.iter().skip(1).map(String::as_str).collect();
    let shown = checked(&p, &args);
    assert_eq!(shown.len(), 3, "{shown:#?}");
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    assert!(
        text.contains("  see the 3 report(s): heki check "),
        "{text}"
    );

    // A baseline that allows the comment both rules bring.
    p.write(
        "b.toml",
        "version = 2\n\n[[entries]]\npath = \"app.py\"\nqualname = \"g\"\nrule_code = \"inline-suppression\"\ntarget = \"# noqa\"\ncount = 1\n",
    );
    let (code, text, err) = p.heki(&["recommend", "--all", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        text.contains("  see the 3 report(s), 2 regression(s) among them: heki check "),
        "{text}"
    );
}

/// A comment that names a rule is reported whichever rules run: it is among the reports now, and
/// the rule it names brings no other. The bare one beside it counts for the rule it hides.
#[test]
fn a_comment_naming_a_rule_is_not_among_those_the_rule_brings() {
    let p = Project::new("recommend_rules_named_in_a_comment");
    p.write("heki.toml", "[lint]\ninline-suppressions = \"report\"\n");
    p.write(
        "app.py",
        "async def g(n: int) -> list[int]:\n    out: list[int] = []\n    open(\"data.txt\")  # noqa: E501, async-blocking-fs\n    for i in range(n):\n        out.insert(0, i)  # noqa\n    return out\n",
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    let now = checked(&p, &[]);
    assert_eq!(now.len(), 1, "{now:#?}");
    assert_eq!(now[0]["target"], "# noqa: E501, async-blocking-fs");
    assert_eq!(report["reports_now"]["shown"], 1, "{err}{report:#}");
    for (code, brought) in [("EFF105", 0), ("OPT121", 1)] {
        let advice = rule(&report, code);
        assert_eq!(advice["reports"], brought, "{advice:#}");
        let shown = checked(&p, &["--extend-select", code]);
        assert_eq!(shown.len(), now.len() + brought, "{shown:#?}");
    }
}

/// Two rules each bring a comment of one baseline entry, which allows one: each rule alone adds no
/// regression, and the command that names both adds two. A comment `heki check` reports already
/// takes the place, too.
#[test]
fn comments_of_one_baseline_entry_are_judged_together() {
    let entry = "version = 2\n\n[[entries]]\npath = \"app.py\"\nqualname = \"g\"\nrule_code = \"inline-suppression\"\ntarget = \"# noqa\"\ncount = 1\n";
    let regressions =
        |report: &Value, code: &str| rule(report, code)["baseline"]["regressions"].clone();
    let compared = ["--baseline", "b.toml"];

    let p = Project::new("recommend_rules_comments_of_one_entry");
    p.write("heki.toml", "[lint]\ninline-suppressions = \"report\"\n");
    p.write("b.toml", entry);
    p.write(
        "app.py",
        "async def g(n: int) -> list[int]:\n    out: list[int] = []\n    open(\"data.txt\")  # noqa\n    for i in range(n):\n        out.insert(0, i)  # noqa\n    return out\n",
    );
    let (_, report, err) = recommend_json(&p, &compared);
    for code in ["EFF105", "OPT121"] {
        assert_eq!(regressions(&report, code), 0, "{err}{report:#}");
        let args = ["--baseline", "b.toml", "--extend-select", code];
        assert!(checked(&p, &args).is_empty(), "{code}");
    }
    let (_, text, _) = p.heki(&["recommend", "--all", "--baseline", "b.toml"]);
    let shown = "  see the 2 report(s), 2 regression(s) among them: heki check ";
    assert!(text.contains(shown), "{text}");
    let command = command_shown(&p, &compared);
    let args: Vec<&str> = command.iter().skip(1).map(String::as_str).collect();
    assert_eq!(checked(&p, &args).len(), 2, "{command:?}");

    // The block enables `EFF107`, counted by the verification run, which does not run `EFF101`.
    let p = Project::new("recommend_rules_comment_beside_one_reported_now");
    p.write("heki.toml", "[lint]\ninline-suppressions = \"report\"\n");
    p.write("b.toml", entry);
    p.write(
        "app.py",
        "import asyncio\nimport time\n\n\nasync def work() -> None:\n    pass\n\n\nasync def g() -> None:\n    time.sleep(1)  # noqa\n    task = asyncio.create_task(work())  # noqa\n",
    );
    assert!(checked(&p, &compared).is_empty());
    let (_, report, err) = recommend_json(&p, &compared);
    let advice = rule(&report, "EFF107");
    assert_eq!(advice["in_block"], true, "{err}{advice:#}");
    assert_eq!(regressions(&report, "EFF107"), 1, "{advice:#}");
}

#[test]
fn a_rules_reports_do_not_depend_on_the_other_rules_selected() {
    let p = shop_with_opt_in("recommend_independence");
    let all = every_rule();
    let everything = checked(&p, &["--select", &all]);
    let key = |d: &Value| {
        (
            d["path"].clone(),
            d["line"].clone(),
            d["column"].clone(),
            d["message"].clone(),
            d["certainty"].clone(),
        )
    };
    let codes: BTreeSet<&str> = everything
        .iter()
        .map(|d| d["rule_code"].as_str().unwrap())
        .collect();
    assert!(codes.len() >= 6, "{codes:?}");
    for code in codes {
        let alone: Vec<_> = checked(&p, &["--select", code]).iter().map(key).collect();
        let among: Vec<_> = everything
            .iter()
            .filter(|d| d["rule_code"] == code)
            .map(key)
            .collect();
        assert_eq!(alone, among, "{code}");
    }
}

#[test]
fn a_baseline_splits_each_rules_reports() {
    let p = shop_with_opt_in("recommend_rules_baseline");
    p.write("app/opt_in.py", "");
    let (code, _, err) = p.heki(&[
        "check",
        "--select",
        &every_rule(),
        "--baseline",
        "b.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{err}");
    p.write("app/opt_in.py", OPT_IN);
    p.write(
        "app/lists.py",
        &format!("{LISTS}\ndef more_names(names, source):\n    known = list(source)\n    return [n for n in names if n in known]\n"),
    );
    let (_, report, _) = recommend_json(&p, &["--baseline", "b.toml"]);
    assert_eq!(
        rule(&report, "MUT106")["baseline"],
        json!({"allowed": 0, "regressions": 1})
    );
    // The baseline holds the heuristic `OPT110` report, and the second is new.
    assert_eq!(
        rule(&report, "OPT110")["baseline"],
        json!({"allowed": 1, "regressions": 1})
    );
    let (_, out, _) = p.heki(&["recommend", "--all", "--baseline", "b.toml"]);
    assert!(
        out.contains("  rule    reports  exact  regressions  consequence  ")
            && out.contains("\n  MUT106        1      -            1  bug  "),
        "{out}"
    );
    // A run with the baseline prints the regressions of the reports the command adds.
    let regressions: u64 = (report["rules"].as_array().unwrap().iter())
        .filter_map(|r| r["baseline"]["regressions"].as_u64())
        .sum();
    assert!(
        out.contains(&format!(
            ", {regressions} regression(s) among them: heki check --baseline b.toml --extend-select "
        )),
        "{out}"
    );
    assert_follows_the_schema(&report);
}

#[test]
fn a_rarely_harmful_bug_is_listed_without_entering_the_block() {
    let p = shop("recommend_minor_bug");
    p.write(
        "app/fill.py",
        "from collections.abc import Sequence\n\n\ndef push(items, x):\n    items.append(x)\n\n\n\
         def push_seq(items: Sequence[int], x: int) -> None:\n    push(items, x)\n",
    );
    // `MUT110` runs by default; a selection without it leaves its report off.
    let (_, report, _) = recommend_json(&p, &["--select", "EFF101"]);
    let mut110 = rule(&report, "MUT110");
    assert_eq!(
        (&mut110["consequence"], &mut110["reports"], &mut110["exact"]),
        (&json!("minor-bug"), &json!(1), &json!(0))
    );
    assert_eq!(
        (&mut110["in_block"], &mut110["reason"]),
        (&json!(false), &json!("a bug that is rarely harmful"))
    );
    let (_, out, _) = p.heki(&["recommend", "--all", "--select", "EFF101"]);
    assert!(
        out.contains(
            "\n  MUT110        1      0  minor bug    100% (57-100%), n=5, 2026-12-04   0%         \
             no: a bug that is rarely harmful\n"
        ),
        "{out}"
    );
}

/// `MUT121` has no published measurement: a copy or an unpickled `Tally` has no `_lock`, which
/// `add` reads.
#[test]
fn a_bug_without_an_assessed_harm_is_listed_for_review() {
    let p = shop("recommend_listed_bug");
    p.write(
        "app/tally.py",
        "import threading\n\n\nclass Tally:\n    def __init__(self) -> None:\n        \
         self._lock = threading.Lock()\n        self.counts: dict[str, int] = {}\n\n    \
         def __getstate__(self):\n        \
         return {k: v for k, v in self.__dict__.items() if k != \"_lock\"}\n\n    \
         def add(self, key: str) -> None:\n        with self._lock:\n            \
         self.counts[key] = self.counts.get(key, 0) + 1\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let mut121 = rule(&report, "MUT121");
    assert_eq!(
        (
            &mut121["in_block"],
            &mut121["reports"],
            &mut121["measurement"],
            &mut121["reason"]
        ),
        (
            &json!(false),
            &json!(1),
            &Value::Null,
            &json!("listed for review")
        )
    );
}

/// `MUT101` is exact and opt-in for its share of real harm: few of its exact reports, which fail
/// a run once it is selected, were of real harm. The block lists it for review, among the stable
/// rules, and does not enable it.
#[test]
fn an_exact_rule_opt_in_for_its_harm_is_listed_for_review() {
    let p = shop("recommend_exact_opt_in_bug");
    p.write(
        "app/settings.py",
        "from functools import cached_property\n\n\nclass Settings:\n    \
         def __init__(self, raw: dict[str, str]) -> None:\n        self.raw = raw\n\n    \
         @cached_property\n    def keys(self) -> tuple[str, ...]:\n        \
         return tuple(self.raw)\n\n    def replace(self, raw: dict[str, str]) -> None:\n        \
         self.raw = raw\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let mut101 = rule(&report, "MUT101");
    assert_eq!(
        (
            &mut101["experimental"],
            &mut101["exact"],
            &mut101["in_block"],
            &mut101["reason"]
        ),
        (
            &json!(false),
            &json!(1),
            &json!(false),
            &json!("listed for review")
        )
    );
    assert!(
        !report["config"].to_string().contains("MUT101"),
        "{}",
        report["config"]
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let section = out
        .split("\nRules to turn on\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .unwrap_or_else(|| panic!("{out}"));
    assert!(
        section.contains(
            "\n  MUT101        1      1  bug          90% (79-96%), n=50, 2026-12-04    20%        \
             no: listed for review\n"
        ) && !section.contains("Optional (experimental"),
        "{section}"
    );
}

/// The opt-in `EFF105` on `async def` functions that read files: listed with its exact reports
/// and in the command that shows them, and left out of the block, since it reports slower code.
#[test]
fn an_opt_in_rule_reporting_slower_code_is_listed_without_entering_the_block() {
    let p = shop("recommend_blocking_fs");
    p.write(
        "app/pages.py",
        "import pathlib\n\n\ndef load(path: str) -> str:\n    with open(path) as f:\n        \
         return f.read()\n\n\nasync def handler(path: str) -> str:\n    return load(path)\n\n\n\
         async def page(name: str) -> str:\n    return pathlib.Path(name).read_text()\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let eff105 = rule(&report, "EFF105");
    assert_eq!(
        (
            &eff105["activation"],
            &eff105["enabled_now"],
            &eff105["reports"],
            &eff105["exact"],
        ),
        (&json!("opt-in"), &json!(false), &json!(2), &json!(2))
    );
    assert_eq!(
        (&eff105["in_block"], &eff105["reason"]),
        (&json!(false), &json!("slower code, not a bug"))
    );
    let block = report["config_toml"].as_str().unwrap();
    assert!(!block.contains("EFF105"), "{block}");
    let command = command_shown(&p, &[]);
    assert!(
        command[2].split(',').any(|code| code == "EFF105"),
        "{command:?}"
    );
    let shown: Vec<(u64, String)> = checked(&p, &["--extend-select", "EFF105"])
        .iter()
        .filter(|d| d["rule_code"] == "EFF105")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(shown, [(10, "exact".to_owned()), (14, "exact".to_owned())]);
}

/// The list a caller passed is changed in place when it is not empty: a heuristic `MUT112`
/// report, a rule right about the code in under 70% of its measured reports.
const CALLERS_LIST: &str = "def lookup(name: str) -> list[str]:\n    return [name]\n\n\n\
def collect(name: str, scopes: list[str] | None = None) -> list[str]:\n    \
use_scopes = scopes or []\n    use_scopes.extend(lookup(name))\n    return use_scopes\n";

/// A list rebuilt on every iteration: an exact `OPT101` report, a rule `heki recommend` suggests.
const REBUILT_TUPLE: &str = "def squares(n: int) -> tuple[int, ...]:\n    out = ()\n    \
for i in range(n):\n        out = out + (i * i,)\n    return out\n";

/// A project with the `MUT112` report of [`CALLERS_LIST`] and, when `suggested`, the `OPT103`
/// report of [`REBUILT_TUPLE`].
fn under_the_bar(name: &str, suggested: bool) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/scopes.py", CALLERS_LIST);
    if suggested {
        p.write("app/concat.py", REBUILT_TUPLE);
    }
    let mut112: Vec<(u64, String)> = checked(&p, &["--select", "MUT112", "--heuristic"])
        .iter()
        .map(|d| {
            let certainty = d["certainty"].as_str().unwrap().to_owned();
            (d["line"].as_u64().unwrap(), certainty)
        })
        .collect();
    assert_eq!(mut112, [(7, "heuristic".to_owned())]);
    p
}

/// The lines of the "Rules to turn on" section of `heki recommend --all`, header first.
fn rules_section(p: &Project) -> Vec<String> {
    let (code, out, _) = p.heki(&["recommend", "--all"]);
    assert_eq!(code, 0, "{out}");
    let section = (out.split("\nRules to turn on\n").nth(1))
        .and_then(|rest| rest.split("\n\n").next())
        .unwrap_or_else(|| panic!("{out}"));
    section.lines().map(str::to_owned).collect()
}

const NOT_SUGGESTED: [&str; 5] = ["EFF112", "EFF114", "EFF117", "MUT111", "MUT112"];

#[test]
fn a_rule_right_in_under_70_percent_of_its_measured_reports_is_not_suggested() {
    let p = under_the_bar("recommend_under_the_bar", true);
    // The table has a row for `OPT103` only, the command and the screen name `OPT103` only, and
    // the rules with no report here leave out the rules not suggested, which are named on a line
    // of their own.
    let section = rules_section(&p);
    assert_eq!(
        section[..5],
        [
            "  rule    reports  exact  consequence  right about the code (published)  real harm  \
             block",
            "  OPT103        1      0  slowdown     100% (93-100%), n=50, 2026-12-04  36%        \
             no: slower code, not a bug",
            "  see the 1 report(s): heki check --extend-select OPT103",
            "  No reports here: 36 rule(s); exact: EFF105, MUT101, OPT110, \
             OPT111, OPT113, OPT120, OPT121, OPT130; heuristic: DATA102, DATA103, DATA104, \
             DATA105, EFF106, EFF107, EFF110, EFF115, EFF118, EFF119, EFF121, EFF124, EFF125, EFF126, \
             IMP101, IMP104, IMP105, IMP106, IMP302, MUT106, MUT107, MUT108, MUT113, \
             MUT115, MUT118, MUT120, MUT121, OPT112",
            "  Not suggested, right about the code in under 70% of their measured reports: EFF112, \
             EFF114, EFF117, MUT111, MUT112",
        ]
    );
    assert_eq!(
        command_shown(&p, &[]),
        ["check", "--extend-select", "OPT103"]
    );
    assert_eq!(
        part(&screen(&p, &[]), "Rules to turn on"),
        [
            "  None: no rule to recommend with these settings",
            "  1 more rule(s) have reports here: heki recommend --all",
        ]
    );
    // The JSON keeps the rule's entry, with its report and the reason.
    let (code, report, _) = recommend_json(&p, &[]);
    assert_eq!(code, 0);
    let mut112 = rule(&report, "MUT112");
    assert_eq!(
        (
            &mut112["reports"],
            &mut112["heuristic"],
            &mut112["in_block"],
            &mut112["reason"]
        ),
        (
            &json!(1),
            &json!(1),
            &json!(false),
            &json!("right about the code in under 70% of its measured reports")
        )
    );
    let right = mut112["measurement"]["right_percent"].as_u64().unwrap();
    assert!(right < 70, "{mut112:#}");
    for code in NOT_SUGGESTED {
        assert_eq!(
            rule(&report, code)["reason"],
            "right about the code in under 70% of its measured reports",
            "{code}"
        );
    }
    let block = report["config_toml"].as_str().unwrap();
    assert!(!block.contains("MUT112"), "{block}");
    // A run that selects each of them has none to leave out.
    let every = NOT_SUGGESTED.join(",");
    let (_, out, _) = p.heki(&["recommend", "--all", "--extend-select", &every]);
    assert!(!out.contains("Not suggested"), "{out}");
}

#[test]
fn a_report_of_a_rule_not_suggested_alone_gives_no_command() {
    let p = under_the_bar("recommend_under_the_bar_alone", false);
    // No row, no command to show the report, and nothing on the screen: the report is counted
    // nowhere.
    assert_eq!(
        rules_section(&p)[..2],
        [
            "  rule    reports  exact  consequence  right about the code (published)  real harm  \
             block",
            "  No reports here: 37 rule(s); exact: EFF105, MUT101, OPT103, \
             OPT110, OPT111, OPT113, OPT120, OPT121, OPT130; heuristic: DATA102, DATA103, \
             DATA104, DATA105, EFF106, EFF107, EFF110, EFF115, EFF118, EFF119, EFF121, EFF124, \
             EFF125, EFF126, IMP101, IMP104, IMP105, IMP106, IMP302, MUT106, MUT107, MUT108, \
             MUT113, MUT115, MUT118, MUT120, MUT121, OPT112",
        ]
    );
    assert_eq!(
        part(&screen(&p, &[]), "Rules to turn on"),
        ["  None: no rule to recommend with these settings"]
    );
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(rule(&report, "MUT112")["reports"], 1);
}

/// A `cached_property` that reads an attribute a method assigns: a heuristic `MUT111` report, a
/// rule right about the code in under 70% of its measured reports.
const STALE_CACHE: &str = "from functools import cached_property\n\n\nclass Basket:\n    \
def __init__(self, price: int, taxed: bool) -> None:\n        self.price = price\n        \
self.taxed = taxed\n\n    @cached_property\n    def total(self) -> int | None:\n        \
return self.price + 1 if self.taxed else None\n\n    def reprice(self, price: int) -> None:\n\
\x20       self.price = price  # heki: ignore[MUT101]\n\n    def show(self) -> int | None:\n\
\x20       return self.total\n";

#[test]
fn the_heuristic_reports_of_a_rule_not_suggested_are_not_counted_as_open_premises() {
    let p = Project::new("recommend_under_the_bar_premises");
    p.write("app/__init__.py", "")
        .write("app/stale.py", STALE_CACHE);
    let mut111: Vec<(u64, String)> = checked(&p, &["--select", "MUT111", "--heuristic"])
        .iter()
        .map(|d| {
            let certainty = d["certainty"].as_str().unwrap().to_owned();
            (d["line"].as_u64().unwrap(), certainty)
        })
        .collect();
    assert_eq!(mut111, [(17, "heuristic".to_owned())]);
    let section = |p: &Project| {
        let (_, out, _) = p.heki(&["recommend", "--all"]);
        let start = out.find("\nWhy some reports are heuristic\n").unwrap();
        let rest = &out[start + 1..];
        rest[..rest.find("\n\n").unwrap_or(rest.len())].to_owned()
    };
    // Alone, the report is counted nowhere: the section has none, and the rule's own entry
    // keeps it.
    assert_eq!(
        section(&p),
        "Why some reports are heuristic\n  No heuristic reports of the exact rules heki recommend suggests."
    );
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(report["open_premises"]["reports"], json!(0), "{report:#}");
    assert_eq!(report["open_premises"]["not_recorded"], json!([]));
    let mut111 = rule(&report, "MUT111");
    assert_eq!(
        (&mut111["reports"], &mut111["heuristic"], &mut111["reason"]),
        (
            &json!(1),
            &json!(1),
            &json!("right about the code in under 70% of its measured reports")
        )
    );
    // Beside a heuristic report of a rule it suggests, only that one is counted.
    let (path, waits) = HEURISTIC_CLAIMS[0];
    p.write(path, waits);
    let text = section(&p);
    assert!(
        text.contains("\n  1 heuristic report(s) of exact claims: EFF101 1\n"),
        "{text}"
    );
    assert!(!text.contains("MUT111"), "{text}");
    let (_, report, _) = recommend_json(&p, &[]);
    let premises = &report["open_premises"];
    assert_eq!(
        (
            &premises["reports"],
            &premises["by_rule"],
            &premises["not_recorded"]
        ),
        (
            &json!(1),
            &json!([{"rule": "EFF101", "reports": 1}]),
            &json!([])
        ),
        "{premises:#}"
    );
    assert_eq!(rule(&report, "MUT111")["reports"], json!(1));
}

#[test]
fn paths_are_written_as_heki_check_writes_them() {
    let p = shop("recommend_below_root");
    p.write("app/sub/__init__.py", "");
    // Run from below the project root: the root and the files outside the working directory
    // are written as they are, the files below it relative to it.
    let out = common::heki_command()
        .args(["recommend", "--output-format", "json", "sub"])
        .current_dir(p.dir.join("app"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let root = report["root"].as_str().unwrap();
    let name = p.dir.file_name().unwrap().to_str().unwrap();
    assert!(root.ends_with(name) && root != name, "{root}");
    assert_eq!(
        report["config_file"],
        json!(format!("{root}/pyproject.toml"))
    );
    assert_eq!(report["analyzed"]["paths"], json!(["sub"]));
    let left_out: Vec<&str> = report["analyzed"]["left_out"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    assert!(
        left_out.contains(&"api.py")
            && left_out.contains(&format!("{root}/tests/test_a.py").as_str()),
        "{left_out:?}"
    );
}

/// Heuristic reports of exact claims, one per closer: `EFF101` (a branch skips the wait: code),
/// `EFF102` (a loop over a library result the catalog does not size: heki's catalog), `OPT113`
/// (items of unknown type: two annotations), and `OPT110` (a loop the code counts: a condition of
/// the exact tier, nothing to apply). `handle_quietly`'s report is suppressed.
const HEURISTIC_CLAIMS: [(&str, &str); 4] = [
    (
        "app/waits.py",
        "import time\n\n\ndef pause(flag):\n    if flag:\n        return None\n    time.sleep(1)\n\n\n\
         async def handle(flag):\n    pause(flag)\n\n\nasync def handle_quietly(flag):\n    \
         pause(flag)  # heki: ignore[EFF101]\n",
    ),
    (
        "app/queries.py",
        "import json\n\nimport requests\n\n\ndef process(text: str):\n    \
         for x in json.loads(text):\n        requests.get(x)\n",
    ),
    (
        "app/joins.py",
        "from dataclasses import dataclass\n\n\n@dataclass\nclass Left:\n    key: int\n    \
         other: int = 0\n\n\n@dataclass\nclass Right:\n    key: int\n    payload: int = 0\n\n\n\
         def join(lefts, rights):\n    out = []\n    for a in lefts:\n        for b in rights:\n\
         \x20           if a.key == b.key:\n                out.append((a.other, b.payload))\n    \
         return out\n",
    ),
    (
        "app/counts.py",
        "def count(probes):\n    allowed = list(range(0, 50, 3))\n    hits = []\n    for p in \
         range(40):\n        if p in allowed:\n            hits.append(p)\n    return hits\n",
    ),
];

fn heuristic_claims(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "");
    for (path, text) in HEURISTIC_CLAIMS {
        p.write(path, text);
    }
    p
}

/// The rows of "Why some reports are heuristic" as `(name, cause, closer, reports, only open)`.
fn cause_rows(report: &Value) -> Vec<(String, String, String, u64, u64)> {
    report["open_premises"]["by_cause"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_owned(),
                r["cause"].as_str().unwrap().to_owned(),
                r["closer"].as_str().unwrap().to_owned(),
                r["reports"].as_u64().unwrap(),
                r["only_open"].as_u64().unwrap(),
            )
        })
        .collect()
}

/// A loop over a work list that `pop(0)` takes from: an `OPT120` report that leaves three
/// causes open.
const WORK_LIST: &str = "def steps(final, preds):\n    result = []\n    todo = []\n    seen = set()\n    todo.append(final)\n    while todo:\n        step = todo.pop(0)\n        if step in seen:\n            if step != final:\n                result.remove(step)\n                result.append(step)\n            continue\n        seen.add(step)\n        result.append(step)\n        todo.extend(preds.get(step, ()))\n    return list(reversed(result))\n";

#[test]
fn the_text_lists_every_cause() {
    let p = heuristic_claims("recommend_open_premises_cap");
    p.write("app/steps.py", WORK_LIST);
    let (_, out, _) = p.heki(&["recommend", "--all", "--extend-select", "OPT120"]);
    let start = out.find("\nWhy some reports are heuristic\n").unwrap();
    let section = out[start + 1..].split("\n\n").next().unwrap();
    let causes = (section.lines()).filter(|l| l.starts_with("    e.g. "));
    assert_eq!(causes.count(), 8, "{section}");
}

#[test]
fn heuristic_reports_are_counted_by_the_premise_they_leave_open_and_why() {
    let p = heuristic_claims("recommend_open_premises");
    let (code, report, _) = recommend_json(&p, &[]);
    assert_eq!(code, 0);
    let section = &report["open_premises"];
    assert_eq!(section["reports"], json!(4), "{section:#}");
    assert_eq!(
        section["by_rule"],
        json!([{"rule": "EFF101", "reports": 1}, {"rule": "EFF102", "reports": 1},
               {"rule": "OPT110", "reports": 1}, {"rule": "OPT113", "reports": 1}])
    );
    let row = |name: &str, cause: &str, closer: &str, reports: u64, only: u64| {
        (
            name.to_owned(),
            cause.to_owned(),
            closer.to_owned(),
            reports,
            only,
        )
    };
    // The causes left open alone first; the two that one report leaves open together after.
    assert_eq!(
        cause_rows(&report),
        vec![
            row("Every return", "not-made-on-every-return", "code", 1, 1),
            row("Origin", "library-call-without-items", "heki-catalog", 1, 1),
            row("Trip count open", "trip-count-fixed", "none", 1, 1),
            row("Equality of keys", "item-type-unknown", "annotation", 1, 0),
            row(
                "Idle on a mismatch",
                "iterable-type-unknown",
                "annotation",
                1,
                0
            ),
        ]
    );
    let by_cause = section["by_cause"].as_array().unwrap();
    assert_eq!(
        (&by_cause[0]["kind"], &by_cause[2]["kind"]),
        (&json!("premise"), &json!("condition"))
    );
    assert_eq!(
        by_cause[0]["rules"],
        json!([{"rule": "EFF101", "reports": 1, "only_open": 1}])
    );
    assert_eq!(
        by_cause[0]["examples"],
        json!([{"path": "app/waits.py", "line": 11, "column": 5, "rule": "EFF101",
                "at": {"path": "app/waits.py", "line": 7, "column": 5}, "detail": null}])
    );
    assert_eq!(
        by_cause[2]["examples"][0]["detail"],
        json!("the loop runs at most 40 times")
    );
    assert_eq!(
        section["combinations"],
        json!([{"reports": 1, "open": [
            {"kind": "premise", "name": "Equality of keys", "cause": "item-type-unknown"},
            {"kind": "premise", "name": "Idle on a mismatch", "cause": "iterable-type-unknown"}]}])
    );
    assert_eq!(
        (&section["not_recorded"], &section["truncated"]),
        (&json!([]), &json!(false))
    );
    // Nothing of this section enters the block: it holds the rules the rules section enables.
    let enabled: Vec<&Value> = (report["rules"].as_array().unwrap().iter())
        .filter(|r| r["in_block"] == true)
        .map(|r| &r["code"])
        .collect();
    assert_eq!(
        report["config"],
        json!({"lint": {"extend-select": enabled}}),
        "{report:#}"
    );
    assert_follows_the_schema(&report);
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let text = out
        .split("\nWhy some reports are heuristic\n")
        .nth(1)
        .and_then(|rest| rest.split("\n\n").next())
        .unwrap_or_else(|| panic!("{out}"));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[..3],
        [
            "  4 heuristic report(s) of exact claims: EFF101 1, EFF102 1, OPT110 1, OPT113 1",
            "  premise: cause                                 reports  only open  closed by",
            "  Every return: not-made-on-every-return               1          1  code",
        ],
        "{text}"
    );
    assert_eq!(lines[4], "    e.g. app/waits.py:11 EFF101", "{text}");
    for line in [
        "  Origin: library-call-without-items                   1          1  heki's catalog",
        "  Trip count open (condition): trip-count-fixed        1          1  none",
        "  Idle on a mismatch: iterable-type-unknown            1          0  annotation",
        "  Nothing here enters the block: an annotation or a change of the code is an edit of \
         the program.",
        "  heki's catalog takes no configuration for the causes it closes: report a case at \
         https://github.com/koxudaxi/heki/issues.",
    ] {
        assert!(lines.contains(&line), "{line}\n{text}");
    }
}

#[test]
fn closing_the_cause_in_the_code_makes_the_report_exact() {
    let p = heuristic_claims("recommend_open_premises_closed");
    let closed = [
        // The branch that skips the wait.
        ("app/waits.py", "    if flag:\n        return None\n", ""),
        // The two annotations.
        (
            "app/joins.py",
            "def join(lefts, rights):",
            "def join(lefts: list[Left], rights: list[Right]):",
        ),
        // A loop over the data, whose items the probe turns into ints.
        (
            "app/counts.py",
            "range(40):\n        if p in allowed:",
            "probes:\n        if int(p) in allowed:",
        ),
    ];
    for (path, open, close) in closed {
        let (_, text) = HEURISTIC_CLAIMS.iter().find(|(p, _)| *p == path).unwrap();
        p.write(path, &text.replace(open, close));
    }
    let shown = checked(&p, &["--select", "EFF101,OPT110,OPT113"]);
    let exact: Vec<(&str, &str)> = shown
        .iter()
        .filter(|d| d["certainty"] == "exact")
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap(),
                d["path"].as_str().unwrap(),
            )
        })
        .collect();
    for (rule, path) in [
        ("EFF101", "app/waits.py"),
        ("OPT113", "app/joins.py"),
        ("OPT110", "app/counts.py"),
    ] {
        assert!(exact.contains(&(rule, path)), "{rule} {path}: {shown:#?}");
    }
    // What stays heuristic is the cause only heki's catalog closes.
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(
        cause_rows(&report),
        vec![(
            "Origin".to_owned(),
            "library-call-without-items".to_owned(),
            "heki-catalog".to_owned(),
            1,
            1
        )]
    );
    // Without heuristic reports of exact claims, the section says so.
    p.write("app/queries.py", "");
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\nWhy some reports are heuristic\n  No heuristic reports of the exact rules heki recommend suggests.\n"
        ),
        "{out}"
    );
}

/// Calls heki is blind to: library names the catalog has no entry for (`stripe`, a package it
/// does not cover; `requests.utils.quote`, a name of a package it covers), awaited or not, on an
/// event loop or in a loop over a parameter; a call on an unannotated parameter; and a function
/// with an A1 hazard.
const BLIND: &str = "\
import requests
import stripe


async def pay(amount):
    return stripe.Charge.create(amount=amount)


async def refund(amount):
    return await stripe.Refund.create_async(amount=amount)


def capture_all(charges: list[str]):
    for charge in charges:
        stripe.Charge.capture(charge)


async def link(path: str):
    return requests.utils.quote(path)


def sync_job(client):
    return client.get(\"/jobs\")


async def poll(client):
    return sync_job(client)


def introspect():
    return locals()
";

/// `(symbol, calls, awaited, on event loop, in loops, if it waits, if it sends a query)` of each
/// name of `list`.
fn symbol_rows(list: &Value) -> Vec<(String, Value, Value)> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["symbol"].as_str().unwrap().to_owned(),
                json!([s["calls"], s["awaited"], s["on_event_loop"], s["in_loops"]]),
                json!([s["if_waits"], s["if_queries"]]),
            )
        })
        .collect()
}

#[test]
fn library_names_without_a_catalog_entry_are_listed_with_what_heki_would_report() {
    let p = Project::new("recommend_uncatalogued");
    p.write("app/__init__.py", "").write("app/pay.py", BLIND);
    let (code, report, _) = recommend_json(&p, &[]);
    assert_eq!(code, 0);
    let blind = &report["blind_spots"];
    let packages = blind["uncatalogued"].as_array().unwrap();
    assert_eq!(packages.len(), 1, "{blind:#}");
    assert_eq!(
        (&packages[0]["package"], &packages[0]["calls"]),
        (&json!("stripe"), &json!(3))
    );
    let tried = |eff101: u64, eff103: u64| json!([{"exact": eff101, "heuristic": 0}, {"exact": eff103, "heuristic": 0}]);
    // On the event loop it would wait there; in a loop over a parameter it would send a query
    // per item; awaited, it holds nothing up.
    assert_eq!(
        symbol_rows(&packages[0]["symbols"]),
        vec![
            (
                "stripe.Charge.create".to_owned(),
                json!([1, 0, 1, 0]),
                tried(1, 0)
            ),
            (
                "stripe.Charge.capture".to_owned(),
                json!([1, 0, 0, 1]),
                tried(0, 1)
            ),
            (
                "stripe.Refund.create_async".to_owned(),
                json!([1, 1, 0, 0]),
                tried(0, 0)
            ),
        ]
    );
    assert_eq!(
        packages[0]["symbols"][0]["examples"],
        json!([{"path": "app/pay.py", "line": 6, "column": 12, "function": "app.pay.pay"}])
    );
    // A name of a package the catalog covers is listed when heki would report through it.
    assert_eq!(
        symbol_rows(&blind["catalog_may_miss"]),
        vec![(
            "requests.utils.quote".to_owned(),
            json!([1, 0, 1, 0]),
            tried(1, 0)
        )]
    );
    assert_eq!(
        (&blind["totals"]["tried"], &blind["totals"]["not_tried"]),
        (&json!(4), &json!(0))
    );
    // A parameter the module only reads (a suggestion) is tried first. Every function of the
    // module reaches code heki does not see, so no effect boundary is drawn around it.
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "annotation-trial"},
               {"label": "hypothetical-catalog"}])
    );
    // No catalog entry enters the block, and no count of reports takes the trial's.
    assert_eq!(report["config"], json!({}), "{report:#}");
    assert_eq!(report["reports_now"]["shown"], json!(0));
    // `EFF101` withholds no report here, so it is not listed.
    assert!(
        report["rules"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["code"] != "EFF101"),
        "{report:#}"
    );
    assert!(
        report["notes"][0]
            .as_str()
            .unwrap()
            .starts_with("\"if it waits\" and \"if it sends a query\" come from a trial run"),
        "{report:#}"
    );
    assert_follows_the_schema(&report);
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    for line in [
        "  calls of packages heki's catalog does not cover: 3 call(s) of 3 name(s) in 1 \
         package(s)",
        // The two methods of one class are one row.
        "    name                     calls  async  loops  if it waits     if it sends a query",
        "    stripe.Charge (2 names)      2      1      1  EFF101 1 exact  EFF103 1 exact",
        "    and 1 more name(s) whose trial changes no report (stripe.Refund.create_async)",
        "    requests.utils.quote      1      1      0  EFF101 1 exact  -",
        "  if it waits, if it sends a query: what heki check would print if the call waited on \
         the network or sent a database query; a trial, not a fact (Notes)",
        "  1 function(s) with an A1 hazard, 0 of them too large to model: the Soundness lane \
         proves nothing in them (`heki assumptions` lists them)",
    ] {
        assert!(out.lines().any(|l| l == line), "{line}\n{out}");
    }
    assert!(
        out.contains("(if they do, report them at https://github.com/koxudaxi/heki/issues)"),
        "{out}"
    );
    // A name whose trial changes no report comes after those whose trial changes one, however
    // busy it is (on the event loop in test code, where `EFF101` reports nothing); the JSON keeps
    // its order by reach.
    p.write(
        "tests/test_refunds.py",
        "import stripe\n\n\nasync def test_refunds():\n    stripe.Refund.create_async(amount=1)\n    \
         stripe.Refund.create_async(amount=2)\n",
    );
    let (_, busy, _) = recommend_json(&p, &[]);
    assert_eq!(
        busy["blind_spots"]["uncatalogued"][0]["symbols"][0]["symbol"],
        "stripe.Refund.create_async"
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n    stripe.Charge (2 names)      2      1      1  EFF101 1 exact  EFF103 1 exact\n    \
             and 1 more name(s) whose trial changes no report (stripe.Refund.create_async)\n"
        ),
        "{out}"
    );
    std::fs::remove_file(p.dir.join("tests/test_refunds.py")).unwrap();
    // What the trial counts is what `heki check` prints with such an entry.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"stripe.Charge.create\"\n\
         effects = [\"blocking_net\", \"db_query\"]\n",
    );
    let shown = checked(&p, &["--select", "EFF101,EFF103"]);
    let through: Vec<&Value> = shown
        .iter()
        .filter(|d| d["target"] == "stripe.Charge.create")
        .collect();
    assert_eq!(through.len(), 1, "{shown:#?}");
    assert_eq!(through[0]["rule_code"], "EFF101");
    // With an entry, the name is no longer one heki cannot see.
    let (_, entered, _) = recommend_json(&p, &[]);
    let names: Vec<String> = symbol_rows(&entered["blind_spots"]["uncatalogued"][0]["symbols"])
        .into_iter()
        .map(|(s, _, _)| s)
        .collect();
    assert_eq!(
        names,
        ["stripe.Charge.capture", "stripe.Refund.create_async"]
    );
}

#[test]
fn calls_heki_does_not_resolve_are_listed_with_why() {
    let p = Project::new("recommend_unresolved");
    p.write("app/__init__.py", "").write("app/pay.py", BLIND);
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    assert_eq!(
        blind["unresolved"],
        json!([{"function": "app.pay.sync_job", "path": "app/pay.py",
                "reason": "unannotated-parameter", "parameter": "client", "names": ["get"],
                "code": "own", "reaches_blocking": false, "calls": 1, "awaited": 0, "on_event_loop": 1, "in_loops": 0,
                "examples": [{"path": "app/pay.py", "line": 23, "column": 12,
                              "function": "app.pay.sync_job"}]}])
    );
    assert_eq!(
        (
            &blind["totals"]["unresolved_by_reason"],
            &blind["a1_hazards"]
        ),
        (
            &json!({"unannotated-parameter": 1}),
            &json!({"functions": 1, "unmodeled": 0})
        )
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n  calls heki does not resolve: 1 call(s) in 1 function(s)\n    function          \
             calls  async  loops  blocking  why\n    app.pay.sync_job      1      1      0  -  \
             \x20      parameter `client` has no annotation (get)\n"
        ),
        "{out}"
    );
}

/// A lambda's parameter cannot be annotated: a call on it is `lambda-parameter`, whose advice
/// names the callable the lambda is passed to and the `lambda-parameters` table, and it is no
/// part of the "annotate the parameters" count. A lambda that is passed to no call is
/// `unpassed-lambda-parameter`: the advice is a named function.
#[test]
fn a_call_on_a_lambda_parameter_is_not_asked_an_annotation() {
    let p = Project::new("recommend_lambda_parameter");
    p.write("pkg/__init__.py", "").write(
        "pkg/m.py",
        "from collections.abc import Callable\nfrom dataclasses import dataclass\n\n\n\
         @dataclass(frozen=True)\nclass Loose:\n    when: Callable[..., bool]\n\n\n\
         def table():\n    return (Loose(lambda q: q.go()),)\n\n\n\
         def named(q):\n    return q.go()\n\n\n\
         def factory():\n    return lambda r: r.go()\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    let reasons: Vec<(&str, &str, &str)> = blind["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["function"].as_str().unwrap(),
                g["reason"].as_str().unwrap(),
                g["parameter"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [
            (
                "pkg.m.factory.<locals>.<lambda>",
                "unpassed-lambda-parameter",
                "r"
            ),
            ("pkg.m.named", "unannotated-parameter", "q"),
            ("pkg.m.table.<locals>.<lambda>", "lambda-parameter", "q"),
        ]
    );
    assert_eq!(
        blind["totals"]["unresolved_by_reason"],
        json!({
            "unannotated-parameter": 1,
            "lambda-parameter": 1,
            "unpassed-lambda-parameter": 1
        })
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "parameter `q` of a lambda has no class: type the parameter of the callable the \
             lambda is passed to, or name its classes in a `lambda-parameters` table (go)"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "parameter `r` of a lambda that is passed to no call has no class: use a named \
             function with an annotated parameter (go)"
        ),
        "{out}"
    );
}

/// A lambda that reaches a call through a conditional expression is passed to it: the join of the
/// two branches is the argument. One that is never passed stays `unpassed-lambda-parameter`.
#[test]
fn a_lambda_passed_through_a_conditional_expression_is_a_passed_lambda() {
    let p = Project::new("recommend_lambda_conditional");
    p.write("pkg/__init__.py", "").write(
        "pkg/m.py",
        "def register(callback):\n    return callback\n\n\n\
         def passed(debug):\n    callback = (lambda x: x.trace()) if debug else (lambda x: x.run())\n    \
         return register(callback)\n\n\n\
         def kept(debug):\n    callback = (lambda y: y.trace()) if debug else (lambda y: y.run())\n    \
         return callback\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let reasons: Vec<(&str, &str, &str)> = report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| {
            (
                g["function"].as_str().unwrap(),
                g["reason"].as_str().unwrap(),
                g["parameter"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [
            (
                "pkg.m.kept.<locals>.<lambda>",
                "unpassed-lambda-parameter",
                "y"
            ),
            ("pkg.m.passed.<locals>.<lambda>", "lambda-parameter", "x"),
        ]
    );
}

/// The annotation `recommend` advises for a lambda joined by a conditional expression applies: the
/// lambda passed through the join to a typed callable parameter has a class for its parameter and
/// is no longer listed, and the one passed to an untyped parameter keeps its reason.
#[test]
fn a_joined_lambda_is_typed_by_the_callable_parameter_it_is_passed_to() {
    let p = Project::new("recommend_lambda_joined_typed");
    p.write("pkg/__init__.py", "").write(
        "pkg/m.py",
        "from collections.abc import Callable\n\n\n\
         class Job:\n    def trace(self):\n        return 1\n\n    def run(self):\n        return 2\n\n\n\
         def typed(callback: Callable[[Job], int]):\n    return callback(Job())\n\n\n\
         def untyped(callback):\n    return callback\n\n\n\
         def passed(debug: bool):\n    callback = (lambda x: x.trace()) if debug else (lambda x: x.run())\n    \
         return typed(callback)\n\n\n\
         def passed_untyped(debug: bool):\n    callback = (lambda y: y.trace()) if debug else (lambda y: y.run())\n    \
         return untyped(callback)\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let reasons: Vec<(&str, &str, &str)> = report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["function"].as_str().unwrap().ends_with("<lambda>"))
        .map(|g| {
            (
                g["function"].as_str().unwrap(),
                g["reason"].as_str().unwrap(),
                g["parameter"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [(
            "pkg.m.passed_untyped.<locals>.<lambda>",
            "lambda-parameter",
            "y"
        )]
    );
}

/// A subdirectory application whose directories are imported as top-level packages.
fn subdirectory_app(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "backend/config/env.py",
        "import time\n\n\ndef load():\n    time.sleep(1)\n    return {}\n",
    )
    .write(
        "backend/main.py",
        "from config.env import load\nimport config.env\n\n\nasync def handler():\n    return \
         load()\n\n\nasync def other():\n    return config.env.load()\n",
    )
    // An import that names a project module now, and still does with the source root.
    .write("backend/config/settings.py", "from . import env\n");
    p
}

#[test]
fn a_block_setting_src_is_verified_with_it() {
    let p = subdirectory_app("recommend_source_root_verified");
    p.write(
        "backend/tasks.py",
        "import asyncio\n\n\nasync def work():\n    await asyncio.sleep(1)\n\n\n\
         async def start():\n    task = asyncio.create_task(work())\n    await asyncio.sleep(0)\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    assert_eq!(
        report["config"],
        json!({"lint": {"extend-select": ["EFF107"]}, "src": ["backend"]})
    );
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "source-roots"},
               {"label": "source-root-discovery"}, {"label": "verification"}])
    );
    assert_eq!(
        (&report["rules"][0]["code"], &report["rules"][0]["reports"]),
        (&json!("EFF107"), &json!(1)),
        "{report:#}"
    );
    assert_follows_the_schema(&report);
}

/// The paths of the `EFF101` reports `heki check` prints, sorted.
fn waits_reported(p: &Project) -> Vec<String> {
    let mut paths: Vec<String> = checked(p, &["--select", "EFF101"])
        .iter()
        .map(|d| d["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    paths
}

/// `pyproject.toml` with the block `report` prints.
fn apply_block(p: &Project, report: &Value) {
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{block}"),
    );
}

#[test]
fn a_directory_whose_files_imports_name_becomes_a_source_root_after_its_trial() {
    let p = subdirectory_app("recommend_source_root");
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    assert_eq!(
        blind["source_roots"],
        json!([{"directory": "backend", "imports": 2, "holds": null, "in_block": true,
                "reason": "its imports resolve, and no import, contract, or baseline entry loses its module",
                "examples": [
                    {"path": "backend/main.py", "line": 1, "name": "config.env.load"},
                    {"path": "backend/main.py", "line": 2, "name": "config.env"}]}])
    );
    // The calls into those files are the project's, not a library's.
    assert_eq!(blind["uncatalogued"], json!([]));
    assert_eq!(blind["totals"]["below_source_roots"], json!(2));
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "source-roots"},
               {"label": "source-root-discovery"}])
    );
    assert_eq!(report["config"], json!({"src": ["backend"]}));
    assert_follows_the_schema(&report);
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n  source root `backend`: 2 import(s) name its files (config.env.load, config.env): \
             in the block\n"
        ) && out.ends_with(
            "\npyproject.toml: keys to add or change\n  [tool.heki]\n  src = [\"backend\"]\n"
        ),
        "{out}"
    );
    // With the block, the imports resolve: the waits below the handlers are reported.
    assert_eq!(waits_reported(&p), Vec::<String>::new());
    apply_block(&p, &report);
    assert_eq!(waits_reported(&p), ["backend/main.py", "backend/main.py"]);
    let (_, again, _) = recommend_json(&p, &[]);
    assert_eq!(again["blind_spots"]["source_roots"], json!([]));
}

#[test]
fn a_source_root_stays_out_when_a_name_the_configuration_uses_would_change() {
    let reason = |p: &Project, args: &[&str]| {
        let (_, report, _) = recommend_json(p, args);
        let roots = &report["blind_spots"]["source_roots"];
        assert_eq!(roots[0]["in_block"], json!(false), "{roots:#}");
        assert_eq!(report["config"], json!({}));
        assert_follows_the_schema(&report);
        roots[0]["reason"].as_str().unwrap().to_owned()
    };
    // A baseline entry naming a module below the directory: the reports' keys would name it
    // otherwise.
    let p = subdirectory_app("recommend_source_root_baseline");
    p.write(
        "b.toml",
        "version = 2\n\n[[entries]]\npath = \"backend/main.py\"\nqualname = \"handler\"\n\
         rule_code = \"EFF201\"\ntarget = \"backend.config.env.load->await\"\ncount = 1\n",
    );
    assert_eq!(
        reason(&p, &["--baseline", "b.toml"]),
        "the baseline names `backend.config.env.load`, which heki would write `config.env.load`"
    );
    // A contract that can name code there, by the text of an entry before its first wildcard.
    let kept_out = |entry: &str| {
        format!(
            "{entry} of the effect-boundaries contract `config` may name other code with it. To \
             add it all the same, set `src = [\"backend\"]` and compare `heki inspect --contracts` \
             before and after"
        )
    };
    let contract = |scope: &str| {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"config\"\n\
                 scopes = [\"{scope}\"]\nforbid = [\"blocking\"]\n"
            ),
        );
        reason(&p, &[])
    };
    assert_eq!(
        contract("backen[d].config.env"),
        kept_out("`backen[d].config.env` (scopes)")
    );
    assert_eq!(
        contract("backend.config.env.load"),
        kept_out("`backend.config.env.load` (scopes)")
    );
    // A dotted name is anchored at its top-level module, so `config.env.load` names the
    // definition only under the new name; `handler` names the same function under both.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"config\"\n\
         scopes = [\"handler\"]\nforbid-calls = [\"config.env.load\"]\n",
    );
    assert_eq!(
        reason(&p, &[]),
        kept_out("`config.env.load` (forbid-calls)")
    );
    // Patterns that name no module of the directory let it in; the files left out, read or not,
    // are judged too.
    p.write(
        "pyproject.toml",
        r#"[project]
name = "t"

[[tool.heki.effect-boundaries]]
name = "config"
scopes = ["handler"]
forbid = ["blocking"]

[[tool.heki.write-owners]]
name = "w"
targets = ["Model.items['k']"]
allowed-writers = ["Store.*"]

[[tool.heki.read-owners]]
name = "r"
targets = ["Model.x"]
allowed-readers = ["Store.*"]

[[tool.heki.call-owners]]
name = "c"
targets = ["Ledger.post"]
allowed-callers = ["Store.*"]

[[tool.heki.readonly-returns]]
name = "ro"
producers = ["Schema.fields"]

[[tool.heki.invalidation]]
name = "i"
targets = ["Model.x"]
invalidators = ["Index.refresh"]
"#,
    )
    .write("backend/api/main.py", &p.read("backend/main.py"))
    .write("backend/jobs.py", "def run():\n    pass\n")
    .write("backend/broken.py", "def broken(:\n")
    .write("scripts/broken.py", "def broken(:\n");
    let paths = ["backend/api", "backend/config"];
    let (_, report, _) = recommend_json(&p, &paths);
    assert_eq!(
        report["analyzed"]["left_out"]["files"],
        json!([
            "backend/broken.py",
            "backend/jobs.py",
            "backend/main.py",
            "scripts/broken.py"
        ])
    );
    assert_eq!(
        report["config"]["src"],
        json!(["backend"]),
        "{:#}",
        report["blind_spots"]["source_roots"]
    );
    // An import that resolves now and would not, also in a file the paths given leave out.
    let q = subdirectory_app("recommend_source_root_import");
    q.write("tools.py", "import time\nimport backend.config.env\n");
    let lost =
        "`backend.config.env` in tools.py would name no project module, not backend/config/env.py";
    assert_eq!(reason(&q, &[]), lost);
    assert_eq!(reason(&q, &["backend"]), lost);
    // Two files that would define one module, one of which heki cannot parse.
    let r = subdirectory_app("recommend_source_root_shared");
    r.write("main.py", "def broken(:\n");
    assert_eq!(
        reason(&r, &[]),
        "backend/main.py and main.py would each define module `main`"
    );
}

#[test]
fn the_text_counts_the_source_roots_past_the_first_ten() {
    let p = Project::new("recommend_source_root_rows");
    let mut main = String::new();
    for i in 0..12 {
        p.write(&format!("d{i}/m{i}.py"), "");
        main.push_str(&format!("import m{i}\n"));
    }
    p.write("main.py", &main);
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert_eq!(out.matches("\n  source root `d").count(), 10, "{out}");
    assert!(
        out.contains("\n  and 2 more source-root candidate(s)\n"),
        "{out}"
    );
}

#[test]
fn a_source_root_is_not_tried_when_heki_does_not_read_the_files_left_out() {
    let p = subdirectory_app("recommend_source_root_left_out_caps");
    for i in 0..55 {
        p.write(&format!("tests/test_{i:02}.py"), "");
    }
    let (_, report, _) = recommend_json(&p, &["backend"]);
    let roots = &report["blind_spots"]["source_roots"];
    assert_eq!(
        (&roots[0]["in_block"], &roots[0]["reason"]),
        (
            &json!(false),
            &json!(
                "not tried: the paths given leave out more Python files below the project root \
                 than heki reads (50), and a source root may change what those import"
            )
        )
    );
    assert_eq!(report["config"], json!({}));
}

#[test]
fn a_source_root_stays_out_when_a_module_would_gain_a_file() {
    let p = Project::new("recommend_source_root_gains_a_file");
    // `util` is defined twice already; `z` would define it a third time, `w` not.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"x\", \"y\"]\n",
    )
    .write("x/util.py", "")
    .write("y/util.py", "")
    .write("z/util.py", "")
    .write("z/jobs/run.py", "")
    .write("z/main.py", "import jobs.run\n")
    .write("w/tools/run.py", "")
    .write("w/cli.py", "import tools.run\n");
    let (_, report, _) = recommend_json(&p, &[]);
    let verdicts: Vec<(&Value, &Value, &Value)> = (report["blind_spots"]["source_roots"])
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["directory"], &r["in_block"], &r["reason"]))
        .collect();
    assert_eq!(
        verdicts,
        [
            (
                &json!("w"),
                &json!(true),
                &json!(
                    "its imports resolve, and no import, contract, or baseline entry loses its \
                     module"
                )
            ),
            (
                &json!("z"),
                &json!(false),
                &json!("x/util.py, y/util.py and z/util.py would each define module `util`")
            )
        ]
    );
    assert_eq!(report["config"], json!({"src": ["x", "y", "w"]}));
}

#[test]
fn a_source_root_stays_out_when_its_import_would_name_another_roots_file() {
    let p = Project::new("recommend_source_root_own_file");
    // With `a/lib` a source root, `a/lib/c.py` is `c`: once `b` is taken, `lib.c` of `a` names
    // `b`'s file, so `a` stays out, and with it `b`, under which an import `a` was not taken
    // for names a file.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"a/lib\"]\n",
    )
    .write("a/lib/c.py", "")
    .write("a/run.py", "import lib.c\n")
    .write("b/lib/c.py", "")
    .write("b/server.py", "import lib.c\n")
    .write("b/worker.py", "import lib.c\n");
    let (_, report, _) = recommend_json(&p, &[]);
    let verdicts: Vec<(&Value, &Value)> = (report["blind_spots"]["source_roots"])
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["directory"], &r["reason"]))
        .collect();
    assert_eq!(
        verdicts,
        [
            (
                &json!("b"),
                &json!(
                    "`lib.c` in a/run.py would name b/lib/c.py below source root `b`, not the \
                     one of a/run.py: heki cannot tell it is the file meant"
                )
            ),
            (
                &json!("a"),
                &json!("`lib.c` would still name no project module")
            )
        ]
    );
    assert_eq!(report["config"], json!({}));
}

#[test]
fn a_source_root_stays_out_when_an_import_would_name_another_file() {
    let p = Project::new("recommend_source_root_other_file");
    p.write("backend/__init__.py", "")
        .write(
            "backend/lib/config/env.py",
            "import time\n\n\ndef load():\n    time.sleep(1)\n",
        )
        .write("backend/lib/app.py", "import config.env\n")
        // With `backend/lib` a source root, `backend` would still be a module, but the file
        // this import names would be `config.env`.
        .write(
            "main.py",
            "import backend.lib.config.env\n\n\nasync def handler():\n    \
             backend.lib.config.env.load()\n",
        )
        // A candidate the block takes.
        .write(
            "tools/helpers/run.py",
            "import time\n\n\ndef go():\n    time.sleep(1)\n",
        )
        .write(
            "tools/cli.py",
            "import helpers.run\n\n\nasync def main():\n    helpers.run.go()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let roots = &report["blind_spots"]["source_roots"];
    let verdicts: Vec<(&Value, &Value, &Value)> = roots
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["directory"], &r["in_block"], &r["reason"]))
        .collect();
    assert_eq!(
        verdicts,
        [
            (
                &json!("backend/lib"),
                &json!(false),
                &json!(
                    "`backend.lib.config.env` in main.py would name `lib.config.env` of \
                     backend/__init__.py, not backend/lib/config/env.py"
                )
            ),
            (
                &json!("tools"),
                &json!(true),
                &json!(
                    "its imports resolve, and no import, contract, or baseline entry loses its \
                     module"
                )
            )
        ]
    );
    assert_eq!(report["config"], json!({"src": ["tools"]}));
    assert_follows_the_schema(&report);
    // With the block, the import that resolves now still does, and the one of `tools` too.
    assert_eq!(waits_reported(&p), ["main.py"]);
    apply_block(&p, &report);
    assert_eq!(waits_reported(&p), ["main.py", "tools/cli.py"]);
}

#[test]
fn a_source_root_stays_out_when_a_workspace_members_package_would_lose_its_name() {
    let p = Project::new("recommend_source_root_workspace_member");
    p.write(
        "pyproject.toml",
        "[tool.uv.workspace]\nmembers = [\"packages/*\"]\n",
    )
    .write("packages/api/pyproject.toml", "")
    .write("packages/api/acme_api/__init__.py", "")
    .write(
        "packages/api/acme_api/io.py",
        "import time\n\n\ndef get():\n    time.sleep(1)\n",
    )
    // A `src` setting replaces the detection of the members' packages too: below the block's
    // roots this import would name nothing.
    .write(
        "app.py",
        "import acme_api.io\nimport helpers\n\n\nasync def main():\n    acme_api.io.get()\n    \
         helpers.run()\n",
    )
    .write("tools/lib/helpers.py", "def run():\n    pass\n");
    let (_, report, _) = recommend_json(&p, &[]);
    let root = &report["blind_spots"]["source_roots"][0];
    assert_eq!(
        (&root["directory"], &root["in_block"], &root["reason"]),
        (
            &json!("tools/lib"),
            &json!(false),
            &json!(
                "`acme_api.io` in app.py would name no project module, not \
                 packages/api/acme_api/io.py"
            )
        )
    );
    assert_eq!(report["config"].get("src"), None);
    assert_follows_the_schema(&report);
    assert_eq!(waits_reported(&p), ["app.py"]);
}

#[test]
fn a_source_root_stays_out_when_it_would_rename_what_a_root_taken_before_resolves() {
    let p = Project::new("recommend_source_root_nested");
    p.write(
        "a/main.py",
        "import b.c\nimport b.d\n\n\nasync def handler():\n    b.c.load()\n",
    )
    .write("a/b/worker.py", "import c\n")
    .write(
        "a/b/c.py",
        "import time\n\n\ndef load():\n    time.sleep(1)\n",
    )
    .write("a/b/d.py", "");
    let (_, report, _) = recommend_json(&p, &[]);
    let roots = &report["blind_spots"]["source_roots"];
    let verdicts: Vec<(&Value, &Value, &Value)> = roots
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["directory"], &r["imports"], &r["in_block"]))
        .collect();
    assert_eq!(
        verdicts,
        [
            (&json!("a"), &json!(2), &json!(true)),
            (&json!("a/b"), &json!(1), &json!(false))
        ]
    );
    // `b.c` names a file only once `a` is taken; `a/b` would name that file `c`.
    assert_eq!(
        roots[1]["reason"],
        json!("`b.c` in a/main.py would name no project module, not a/b/c.py")
    );
    assert_eq!(report["config"], json!({"src": ["a"]}));
    assert_follows_the_schema(&report);
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n  source root `a/b`: 1 import(s) name its files (c): stays out: `b.c` in \
             a/main.py would name no project module, not a/b/c.py\n"
        ),
        "{out}"
    );
    // With the block, the imports `a` was taken for resolve.
    assert_eq!(waits_reported(&p), Vec::<String>::new());
    apply_block(&p, &report);
    assert_eq!(waits_reported(&p), ["a/main.py"]);
}

#[test]
fn an_import_a_root_taken_before_resolves_by_chance_does_not_hold_back_its_own() {
    let p = Project::new("recommend_source_root_two_services");
    p.write("x/config/__init__.py", "")
        .write("x/run.py", "import config\n")
        .write(
            "y/config/env.py",
            "import time\n\n\ndef load():\n    time.sleep(1)\n",
        )
        // With `x` taken, this names `env` of x/config/__init__.py; it is `y`'s import.
        .write(
            "y/app.py",
            "import config.env\n\n\nasync def handler():\n    config.env.load()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let roots = &report["blind_spots"]["source_roots"];
    let verdicts: Vec<(&Value, &Value)> = roots
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (&r["directory"], &r["in_block"]))
        .collect();
    assert_eq!(
        verdicts,
        [(&json!("x"), &json!(true)), (&json!("y"), &json!(true))]
    );
    assert_eq!(report["config"], json!({"src": ["x", "y"]}));
    // With the block, each service's import names its own file.
    assert_eq!(waits_reported(&p), Vec::<String>::new());
    apply_block(&p, &report);
    assert_eq!(waits_reported(&p), ["y/app.py"]);
}

#[test]
fn a_report_naming_several_library_names_counts_for_the_first() {
    let p = Project::new("recommend_several_names");
    // Every implementation `x.go()` runs calls a library name of its own.
    p.write(
        "app.py",
        "import stripe\n\n\nclass Base:\n    def go(self):\n        stripe.a()\n\n\n\
         class Sub(Base):\n    def go(self):\n        stripe.b()\n\n\n\
         async def handle(x: Base):\n    x.go()\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let symbols = &report["blind_spots"]["uncatalogued"][0]["symbols"];
    assert_eq!(
        (&symbols[0]["symbol"], &symbols[0]["if_waits"]["exact"]),
        (&json!("stripe.a"), &json!(1))
    );
    assert_eq!(
        (&symbols[1]["symbol"], &symbols[1]["if_waits"]["exact"]),
        (&json!("stripe.b"), &json!(0))
    );
    assert!(
        report["notes"].as_array().unwrap().contains(&json!(
            "A report naming several of the library names tried counts for the first by name."
        )),
        "{report:#}"
    );
}

#[test]
fn the_text_lists_the_unresolved_calls_with_the_most_reach_first() {
    let p = Project::new("recommend_unresolved_many");
    let jobs: String = (0..12)
        .map(|i| format!("def job_{i:02}(client):\n    client.run()\n\n\n"))
        .collect();
    p.write(
        "app.py",
        &format!("{jobs}async def poll(client):\n    job_11(client)\n"),
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    assert_eq!(blind["totals"]["unresolved_groups"], json!(12));
    // The call on the event loop first, then by function.
    assert_eq!(blind["unresolved"][0]["function"], json!("app.job_11"));
    assert_eq!(blind["unresolved"][1]["function"], json!("app.job_00"));
    // The functions of one file heki misses the same calls in for the same reason are one row,
    // named after the first.
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n    app.job_11 and 11 more     12      1      0  -         parameter `client` has \
             no annotation (run)\n"
        ),
        "{out}"
    );
    // Test code comes after the rest whatever its reach, as `relax-async-in-tests` judges it: a
    // package directory named `test_*` is no test location. Among the project's own code, the
    // functions with calls on an event loop come first.
    p.write(
        "tests/test_jobs.py",
        "async def test_poll(client):\n    client.run()\n    client.stop()\n",
    )
    .write(
        "test_utils/helpers.py",
        "async def help_poll(client):\n    client.run()\n    client.stop()\n    client.wait()\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let listed: Vec<&str> = (report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter())
    .map(|u| u["function"].as_str().unwrap())
    .collect();
    assert_eq!(
        (listed[..3].to_vec(), listed.last()),
        (
            vec!["test_utils.helpers.help_poll", "app.job_11", "app.job_00"],
            Some(&"tests.test_jobs.test_poll")
        )
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(
        rows,
        ["test_utils.helpers.help_poll", "app.job_11", "1"],
        "{out}"
    );
    assert!(
        out.contains(
            "\n    1 row(s) in tests, samples or vendored code (tests.test_jobs.test_poll)\n"
        ),
        "{out}"
    );
}

#[test]
fn long_lists_fold_into_counts_in_the_text() {
    // A project below the working directory: paths are written below its root.
    let p = Project::new("recommend_long_lists");
    let calls = |package: &str, names: &[String]| -> String {
        let body: String = names
            .iter()
            .map(|n| format!("    {package}.{n}()\n"))
            .collect();
        format!("def use_{package}():\n{body}\n\n")
    };
    let alpha: Vec<String> = (0..60).map(|i| format!("f{i:02}")).collect();
    let beta: Vec<String> = (0..10).map(|i| format!("g{i}")).collect();
    let jobs: String = (0..52)
        .map(|i| format!("def j{i:02}(client):\n    client.run()\n\n\n"))
        .collect();
    p.write("proj/pyproject.toml", "[project]\nname = \"proj\"\n")
        .write("proj/app/__init__.py", "")
        .write(
            "proj/app/calls.py",
            &format!(
                "import alpha\nimport beta\n\n\n{}{}",
                calls("alpha", &alpha),
                calls("beta", &beta)
            ),
        )
        .write("proj/app/jobs.py", &jobs)
        .write(
            "proj/tests/test_jobs.py",
            "async def test_job(client):\n    client.run()\n",
        );
    let (_, report, _) = recommend_json(&p, &["proj"]);
    assert_eq!(report["root"], "proj");
    let totals = &report["blind_spots"]["totals"];
    assert_eq!(
        (
            &totals["tried"],
            &totals["not_tried"],
            &totals["unresolved_groups"]
        ),
        (&json!(64), &json!(6), &json!(53))
    );
    let (_, out, _) = p.heki(&["recommend", "--all", "proj"]);
    // 50 names of `alpha` are listed, and 10 of `beta`, 6 of which are past the 64 tried; no
    // trial changes a report, so there is no table.
    for line in [
        "    54 name(s) whose trial changes no report (alpha.f00, alpha.f01, alpha.f02, ...)",
        "    6 name(s) not tried, past the first 64 by reach",
        "    and 10 more name(s), not listed",
        // The project's own functions come first: the 50 listed are one row. The test function
        // is past them, and listed apart all the same: the code listed apart has a list of its own.
        "    app.jobs.j00 and 49 more     50      0      0  -         parameter `client` has no \
         annotation (run)",
        "    1 row(s) in tests, samples or vendored code (tests.test_jobs.test_job)",
        "    and 2 more group(s), not listed",
    ] {
        assert!(out.lines().any(|l| l == line), "{line}\n{out}");
    }
    assert!(!out.contains("a trial, not a fact"), "{out}");
}

/// Receivers whose trial changes a report and unresolved rows past the ten the text lists are
/// counted, and a function missed for two reasons is one row.
#[test]
fn rows_past_the_text_limit_are_counted() {
    let p = Project::new("recommend_rows_past_the_limit");
    let imports: String = (0..11).map(|i| format!("import lib{i}\n")).collect();
    let calls: String = (0..11).map(|i| format!("    lib{i}.go()\n")).collect();
    p.write("pyproject.toml", "[project]\nname = \"proj\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/main.py",
            &format!("{imports}\n\nasync def main():\n{calls}"),
        );
    for i in 0..11 {
        p.write(
            &format!("app/m{i:02}.py"),
            "def f(a, b):\n    a.run()\n    b.walk()\n",
        );
    }
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    for line in [
        "    and 1 more receiver(s) whose trial changes a report",
        "    and 1 more row(s)",
    ] {
        assert!(out.lines().any(|l| l == line), "{line}\n{out}");
    }
    // Functions missed in test code only are listed apart, with no row of the project's own.
    let tests = Project::new("recommend_unresolved_in_tests_only");
    tests
        .write("pyproject.toml", "[project]\nname = \"proj\"\n")
        .write("app/__init__.py", "")
        .write(
            "tests/test_app.py",
            "def test_job(client):\n    client.run()\n",
        );
    let (_, out, _) = tests.heki(&["recommend", "--all"]);
    assert!(out.contains("in tests, samples or vendored code"), "{out}");
}

/// Among the functions of the project's own code off the event loop, the one with the most calls
/// in loops comes first, then the one with the most groups.
#[test]
fn unresolved_calls_in_loops_come_before_more_groups() {
    let p = Project::new("recommend_unresolved_in_loops");
    p.write("pyproject.toml", "[project]\nname = \"proj\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/parse.py",
            "def spread(a, b, c):\n    a.run()\n    b.walk()\n    c.stop()\n\n\n\
             def looped(rows):\n    for row in rows:\n        row.read()\n\n\n\
             def once(cell):\n    cell.read()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let listed: Vec<&str> = (report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter())
    .map(|u| u["function"].as_str().unwrap())
    .collect();
    assert_eq!(
        listed,
        [
            "app.parse.looped",
            "app.parse.spread",
            "app.parse.spread",
            "app.parse.spread",
            "app.parse.once"
        ],
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .map(|l| l.split_whitespace().next().unwrap())
        .collect();
    assert_eq!(
        rows,
        ["app.parse.looped", "app.parse.spread", "app.parse.once"],
        "{out}"
    );
    // A method `once` of a class `parse` of the package prints the same name as the function
    // `once` of its module `parse`: two functions, so two rows, each with its own calls.
    p.write(
        "app/__init__.py",
        "class parse:\n    def once(self, cell):\n        cell.read()\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let listed: Vec<(&str, &str)> = (report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter())
    .map(|u| (u["function"].as_str().unwrap(), u["path"].as_str().unwrap()))
    .filter(|(function, _)| *function == "app.parse.once")
    .collect();
    assert_eq!(
        listed,
        [
            ("app.parse.once", "app/__init__.py"),
            ("app.parse.once", "app/parse.py")
        ],
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let rows: Vec<Vec<&str>> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .map(|l| l.split_whitespace().take(2).collect())
        .collect();
    assert_eq!(
        rows,
        [
            ["app.parse.looped", "1"],
            ["app.parse.spread", "3"],
            ["app.parse.once", "1"],
            ["app.parse.once", "1"]
        ],
        "{out}"
    );
}

#[test]
fn a_project_heki_sees_whole_says_so() {
    let p = Project::new("recommend_nothing_unseen");
    p.write("__init__.py", "")
        .write("other.py", "def f() -> int:\n    return 1\n")
        .write(
            "mod.py",
            "from . import other\n\n\ndef g() -> int:\n    return other.f()\n",
        );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\nCode heki cannot see into (no report either way)\n  Nothing: every call resolves, every \
             library name called has a catalog entry, and every function is modeled.\n"
        ),
        "{out}"
    );
}

#[test]
fn an_import_below_several_directories_is_the_one_of_the_importing_files_own() {
    let p = Project::new("recommend_source_root_services");
    p.write("svc_a/utils.py", "def a():\n    pass\n")
        .write("svc_a/jobs.py", "")
        .write("svc_a/views.py", "")
        .write("svc_a/forms.py", "")
        .write(
            "svc_a/main.py",
            "import forms\nimport jobs\nimport utils\nimport views\n\n\ndef run():\n    \
             utils.a()\n",
        )
        .write("svc_b/utils.py", "def b():\n    pass\n")
        // Below both, and in neither: no candidate's. With `svc_a` a source root it would name
        // svc_a/utils.py, which nothing shows it means.
        .write("tool.py", "import utils\n")
        // A candidate taken whether `svc_a` is or not.
        .write("tools/helpers/run.py", "")
        .write("tools/cli.py", "import helpers.run\n");
    let verdict = |p: &Project| {
        let (_, report, _) = recommend_json(p, &[]);
        assert_follows_the_schema(&report);
        let roots = &report["blind_spots"]["source_roots"];
        assert_eq!(roots.as_array().unwrap().len(), 2, "{roots:#}");
        assert_eq!(
            (&roots[0]["directory"], &roots[0]["imports"]),
            (&json!("svc_a"), &json!(4))
        );
        (
            roots[0]["in_block"].clone(),
            roots[0]["reason"].clone(),
            report["config"].clone(),
        )
    };
    // Left out, `svc_a` lets the others be tried again without it.
    assert_eq!(
        verdict(&p),
        (
            json!(false),
            json!(
                "`utils` in tool.py would name svc_a/utils.py below source root `svc_a`, not the \
                 one of tool.py: heki cannot tell it is the file meant"
            ),
            json!({"src": ["tools"]})
        )
    );
    p.write("tool.py", "");
    assert_eq!(verdict(&p).2, json!({"src": ["svc_a", "tools"]}));
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    assert!(
        out.contains(
            "\n  source root `svc_a`: 4 import(s) name its files (forms, jobs, utils, ...): in the \
             block\n"
        ),
        "{out}"
    );
}

#[test]
fn a_regular_package_is_no_source_root_candidate() {
    let p = Project::new("recommend_source_root_package");
    // As a source root, backend/__init__.py would be a module named `__init__`.
    p.write("backend/__init__.py", "")
        .write("backend/config/env.py", "def load():\n    pass\n")
        .write(
            "backend/main.py",
            "import config.env\n\n\ndef run():\n    config.env.load()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    assert_eq!(blind["source_roots"], json!([]));
    assert_eq!(report["config"], json!({}));
    // No source root makes heki follow it: the call stays one heki takes for a library's.
    assert_eq!(blind["uncatalogued"][0]["package"], json!("config"));
}

#[test]
fn a_directory_above_a_source_root_does_not_resolve_what_the_root_names() {
    let p = Project::new("recommend_source_root_above");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"backend/lib\"]\n",
    )
    .write("backend/lib/config/env.py", "def load():\n    pass\n")
    .write("backend/main.py", "import lib.config.env\n");
    let (_, report, _) = recommend_json(&p, &[]);
    let roots = &report["blind_spots"]["source_roots"];
    assert_eq!(
        (
            &roots[0]["directory"],
            &roots[0]["in_block"],
            &roots[0]["reason"]
        ),
        (
            &json!("backend"),
            &json!(false),
            &json!("`lib.config.env` would still name no project module")
        )
    );
}

#[test]
fn names_the_catalog_lacks_come_by_what_heki_would_report_through_them() {
    let p = Project::new("recommend_catalog_may_miss");
    p.write(
        "app.py",
        "import requests\nimport stripe\n# Past the top of the package tree: no module.\n\
         from .. import nothing\n\n\nasync def link(path: str):\n    return \
         requests.utils.quote(path)\n\n\nasync def unlink(path: str):\n    a = \
         requests.utils.unquote(path)\n    b = requests.utils.unquote(path)\n    return a, b\n\n\n\
         def fetch_one(x, flag):\n    if flag:\n        return None\n    return \
         stripe.Charge.retrieve(x)\n\n\ndef fetch_all(items: list[str], flag: bool):\n    for x \
         in items:\n        fetch_one(x, flag)\n",
    );
    let (_, report, _) = recommend_json(&p, &[]);
    let blind = &report["blind_spots"];
    let missing: Vec<(Value, Value)> = blind["catalog_may_miss"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["symbol"].clone(), s["if_waits"]["exact"].clone()))
        .collect();
    assert_eq!(
        missing,
        [
            (json!("requests.utils.unquote"), json!(2)),
            (json!("requests.utils.quote"), json!(1))
        ]
    );
    // A query on some paths only would be reported as heuristic.
    assert_eq!(
        blind["uncatalogued"][0]["symbols"][0]["if_queries"],
        json!({"exact": 0, "heuristic": 1})
    );
    assert_follows_the_schema(&report);
}

/// The report lists the entries of the configured contracts that match nothing in the analyzed
/// files, as `heki check` warns about them, whatever `lint.unmatched-contract-entries` says.
#[test]
fn the_report_lists_the_contract_entries_that_match_nothing() {
    let p = Project::new("recommend_unmatched_entries");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"ignore\"\n\n\
         [[tool.heki.write-owners]]\nname = \"fields\"\n\
         targets = [\"pkg.model.Field.kind\", \"pkg.model.Field.knd\"]\n\
         allowed-writers = [\"pkg.model\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/model.py",
        "class Field:\n    def __init__(self) -> None:\n        self.kind = \"str\"\n",
    );
    let (code, report, err) = recommend_json(&p, &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        report["unmatched_entries"],
        json!([{
            "kind": "write-owners",
            "key": "targets",
            "entry": "pkg.model.Field.knd",
            "contracts": ["fields"],
            "names_no": "attribute, method, or `__dict__` key of `pkg.model.Field`",
            "nearest": ["pkg.model.Field.kind"],
            "entry_at": [{"file": "pyproject.toml", "line": 9}],
            "contracts_at": [{"file": "pyproject.toml", "line": 7}],
        }])
    );
    assert_follows_the_schema(&report);
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    assert!(
        text.contains("\nContract entries that match nothing\n  - `targets` entry `pkg.model.Field.knd` of write-owners `fields` (from pyproject.toml:9; contract at pyproject.toml:7) names no attribute, method, or `__dict__` key of `pkg.model.Field` in the analyzed files; `pkg.model.Field.kind` exists\n"),
        "{text}"
    );
}

#[test]
fn blind_spots_list_tests_samples_and_vendored_code_apart() {
    let p = Project::new("recommend_blind_code_apart");
    p.write("pyproject.toml", "[project]\nname = \"proj\"\n")
        .write("proj/__init__.py", "")
        .write(
            "proj/jobs.py",
            "def poll(client):\n    client.run()\n    client.stop()\n\n\n\
             def ping(client):\n    client.run()\n    client.stop()\n\n\n\
             async def serve(conn):\n    conn.send()\n\n\n\
             def save(path, rows):\n    with open(path, \"w\") as f:\n        f.write(rows.dump())\n",
        )
        .write(
            "proj/_vendor/lib.py",
            "def read(stream):\n    stream.read()\n    stream.seek()\n    stream.close()\n",
        )
        .write(
            "examples/demo.py",
            "def show(x):\n    x.render()\n    x.render_more()\n    x.flush()\n",
        )
        .write(
            "tests/test_jobs.py",
            "async def test_poll(client):\n    client.run()\n    client.stop()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let listed: Vec<(&str, &str, bool)> = (report["blind_spots"]["unresolved"].as_array())
        .unwrap()
        .iter()
        .map(|u| {
            (
                u["function"].as_str().unwrap(),
                u["code"].as_str().unwrap(),
                u["reaches_blocking"].as_bool().unwrap(),
            )
        })
        .collect();
    // The project's own code first: the call on an event loop, then the functions with the
    // most calls; the rest after it, whatever its reach.
    assert_eq!(
        listed,
        [
            ("proj.jobs.serve", "own", false),
            ("proj.jobs.ping", "own", false),
            ("proj.jobs.poll", "own", false),
            ("proj.jobs.save", "own", true),
            ("tests.test_jobs.test_poll", "test", false),
            ("examples.demo.show", "sample", false),
            ("proj._vendor.lib.read", "vendored", false),
        ],
        "{report}"
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls heki does not resolve: "))
        .skip(1)
        .take_while(|l| l.starts_with("    "))
        .collect();
    // `ping` and `poll` call the same methods of a parameter of one name: one row.
    let expected = [
        "    function                   calls  async  loops  blocking  why",
        "    proj.jobs.serve                1      1      0  -         parameter `conn` has no \
         annotation (send)",
        "    proj.jobs.ping and 1 more      4      0      0  -         parameter `client` has no \
         annotation (run, stop)",
        "    proj.jobs.save                 1      0      0  yes       parameter `rows` has no \
         annotation (dump)",
        "    3 row(s) in tests, samples or vendored code (tests.test_jobs.test_poll, \
         examples.demo.show, proj._vendor.lib.read)",
    ];
    assert_eq!(rows, expected, "{out}");
    // No contract is drawn from vendored code or samples.
    let contracts = report["contracts"].to_string();
    assert!(
        !contracts.contains("_vendor") && !contracts.contains("examples"),
        "{contracts}"
    );
}

#[test]
fn library_names_are_one_row_per_receiver_and_test_only_names_apart() {
    let p = Project::new("recommend_blind_receivers");
    p.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/ui.py",
            "import widgets\n\n\nasync def draw(item):\n    panel = widgets.Panel(item)\n    \
             widgets.Panel.draw(panel)\n    widgets.Panel.draw(panel)\n\n\n\
             async def show(item):\n    widgets.render(item)\n",
        )
        .write(
            "tests/test_ui.py",
            "import widgets\n\n\nasync def test_reset():\n    widgets.reset()\n",
        )
        .write(
            "examples/demo.py",
            "import widgets\n\n\nasync def demo():\n    widgets.demo()\n    widgets.zoom()\n    widgets.zoom()\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let codes: BTreeMap<&str, &str> = (report["blind_spots"]["uncatalogued"][0]["symbols"]
        .as_array())
    .unwrap()
    .iter()
    .map(|s| (s["symbol"].as_str().unwrap(), s["code"].as_str().unwrap()))
    .collect();
    assert_eq!(
        codes,
        BTreeMap::from([
            ("widgets.Panel", "own"),
            ("widgets.Panel.draw", "own"),
            ("widgets.demo", "sample"),
            ("widgets.render", "own"),
            ("widgets.reset", "test"),
            ("widgets.zoom", "sample"),
        ]),
        "{report}"
    );
    let (_, out, _) = p.heki(&["recommend", "--all"]);
    let rows: Vec<&str> = (out.lines())
        .skip_while(|l| !l.starts_with("  calls of packages heki's catalog does not cover: "))
        .skip(2)
        .take_while(|l| l.starts_with("    "))
        .map(|l| l.trim_start().split("  ").next().unwrap())
        .collect();
    // The class and its method are one row, the constructor counted with it. The names only a
    // sample calls are apart, the one with the most calls first; a test's call to one waits on nothing `relax-async-in-tests` reports.
    assert_eq!(
        rows,
        [
            "widgets.Panel (2 names)",
            "widgets.render",
            "2 name(s) whose trial changes a report, called only in tests, samples or vendored \
             code (widgets.zoom, widgets.demo)",
            "and 1 more name(s) whose trial changes no report (widgets.reset)",
        ],
        "{out}"
    );
}

#[test]
fn a_module_heki_sees_none_of_gets_no_wall() {
    let p = Project::new("recommend_wall_basis");
    let three = |call: &str| -> String {
        ["a", "b", "c"]
            .iter()
            .map(|f| format!("def {f}(x):\n    return {call}\n\n\n"))
            .collect()
    };
    p.write("pyproject.toml", "[project]\nname = \"app\"\n")
        .write("app/__init__.py", "")
        .write("app/pure.py", &three("x + 1"))
        .write(
            "app/facade.py",
            &format!("import fastnative\n\n\n{}", three("fastnative.run(x)")),
        )
        .write(
            "app/serve.py",
            "from app import facade, pure\n\n\nasync def serve(x):\n    return pure.a(x) + facade.a(x)\n",
        );
    let (_, report, _) = recommend_json(&p, &[]);
    let contracts = report["contracts"].to_string();
    // Each function of `app.facade` calls a library name heki has no catalog entry for: nothing
    // it saw backs a wall around it.
    assert!(contracts.contains("app.pure"), "{contracts}");
    assert!(!contracts.contains("app.facade"), "{contracts}");
}

/// The text report takes the styles of `heki check`'s output, and only escape codes are added:
/// without them it is the plain report. `--color` decides as `heki check --color` does, and JSON
/// and `--diff` are never colored.
#[test]
fn the_text_report_is_colored_as_heki_check_colors() {
    const RESET: &str = "\x1b[0m";
    const BOLD: &str = "\x1b[1m";
    const RULE_CODE: &str = "\x1b[1m\x1b[31m";
    const COMMAND: &str = "\x1b[1m\x1b[96m";
    let p = shop("recommend_colors");
    let title = format!("{BOLD}heki recommend (experimental){RESET} on {BOLD}.{RESET}: 8 file(s)");
    let keys = format!("\n\n{BOLD}pyproject.toml: keys to add or change{RESET}\n");
    let offered = |codes: &str| format!("{COMMAND}heki check --extend-select {codes}{RESET}");
    let all = [
        title.clone(),
        format!("\n{BOLD}Reports now{RESET}  2 shown"),
        format!("\n\n{BOLD}Rules to turn on{RESET}\n"),
        format!("\n  {RULE_CODE}EFF101{RESET}        1      0  bug"),
        format!(
            "\n  see the 3 report(s): {}\n",
            offered("EFF101,OPT101,OPT110")
        ),
        format!("\n\n{BOLD}Notes{RESET}\n"),
        keys.clone(),
    ];
    let screen = [
        title,
        format!("\n\n{BOLD}Rules to turn on{RESET}\n  {RULE_CODE}EFF101 {RESET}    1 report(s)"),
        format!("\n  {} shows them\n", offered("EFF101")),
        format!("here: {COMMAND}heki recommend --all{RESET}\n"),
        format!("\n\n{BOLD}Walls between packages{RESET}\n"),
        keys,
        format!("\n\n{COMMAND}heki recommend --all{RESET} shows the evidence"),
    ];
    let color = ["--color", "always"];
    for (args, expected) in [(&["recommend", "--all"][..], all), (&["recommend"], screen)] {
        let (code, plain, _) = p.heki(args);
        assert_eq!(code, 0);
        assert!(!plain.contains('\x1b'), "{plain}");
        // The cold and the warm run (the cache keeps the colored report apart) print the same.
        let (code, colored, _) = p.heki(&[args, &color].concat());
        assert_eq!(code, 0);
        assert_eq!(common::uncolored(&colored), plain);
        for styled in expected {
            assert!(colored.contains(&styled), "{styled:?} not in {colored:?}");
        }
    }
    let (_, plain, _) = p.heki(&["recommend"]);
    let (_, colored, _) = p.heki(&[&["recommend"][..], &color].concat());
    let run = |args: &[&str], vars: &[(&str, &str)]| {
        let mut command = common::heki_command();
        command
            .args(args)
            .current_dir(&p.dir)
            .envs(vars.iter().copied());
        common::output(&mut command).1
    };
    assert_eq!(run(&["recommend"], &[("FORCE_COLOR", "1")]), colored);
    for (args, vars) in [
        (
            &["recommend", "--color", "never"][..],
            &[("FORCE_COLOR", "1")][..],
        ),
        (&["recommend"], &[("NO_COLOR", "1")]),
        (&["recommend", "--color", "auto"], &[]),
    ] {
        assert_eq!(run(args, vars), plain, "{args:?} {vars:?}");
    }
    for args in [
        &["recommend", "--output-format", "json"][..],
        &["recommend", "--focus", "types", "--diff"],
    ] {
        let machine = run(args, &[]);
        let always = run(&[args, &["--color", "always"]].concat(), &[]);
        assert_eq!(always, machine, "{args:?}");
    }
}

/// The `slot` of each listed `any-value` group, by function.
fn slots(report: &Value) -> BTreeMap<String, Value> {
    (report["blind_spots"]["unresolved"]
        .as_array()
        .unwrap()
        .iter())
    .filter(|u| u["reason"] == "any-value")
    .map(|u| {
        (
            u["function"].as_str().unwrap().to_owned(),
            u["slot"].clone(),
        )
    })
    .collect()
}

#[test]
fn a_call_on_an_any_item_of_an_attribute_names_it_and_offers_the_classes_stored() {
    // Two functions append different classes to one `list[Any]` attribute, and a third calls a
    // member of its items.
    let p = Project::new("recommend_any_slot_toy");
    p.write("pkg/__init__.py", "");
    p.write(
        "pkg/graph.py",
        r#"from __future__ import annotations

from typing import Any


class Reference:
    def __init__(self, path: str) -> None:
        self.path = path
        self.children: list[Any] = []


class DataType:
    def __init__(self, reference: Reference | None, parent: object | None = None) -> None:
        self.reference = reference
        self.parent = parent
        if reference is not None:
            reference.children.append(self)

    def replace_reference(self, reference: Reference) -> None:
        self.reference = reference
        reference.children.append(self)


class DataModel:
    def __init__(self, reference: Reference, base: Reference | None = None) -> None:
        self.reference = reference
        self.base = base
        if base is not None:
            base.children.append(self)


class Leaf:
    def __init__(self) -> None:
        self.users: list[Any] = []

    def add(self, data_type: DataType) -> None:
        self.users.append(data_type)
"#,
    );
    p.write(
        "pkg/passes.py",
        r#"from __future__ import annotations

from pkg.graph import DataType, Leaf, Reference


def delete_duplicate(duplicate: Reference, kept: Reference) -> None:
    for child in list(duplicate.children):
        child.replace_reference(kept)


def collapse_root(root: Reference) -> None:
    root.children = [child for child in root.children if child.parent]


def delete_duplicate_tested(duplicate: Reference, kept: Reference) -> None:
    for child in list(duplicate.children):
        if isinstance(child, DataType):
            child.replace_reference(kept)


def retarget(leaf: Leaf, kept: Reference) -> None:
    for user in leaf.users:
        user.replace_reference(kept)
"#,
    );
    let (_, report, err) = recommend_json(&p, &[]);
    assert_follows_the_schema(&report);
    let slots = slots(&report);
    assert_eq!(
        slots["pkg.passes.delete_duplicate"],
        json!({"holder": "pkg.graph.Reference", "attribute": "children", "part": "items",
               "annotation": "list[Any]", "offer": "list[DataModel | DataType]",
               "typed_dict": null,
               "stores": [{"class": "pkg.graph.DataModel", "path": "pkg/graph.py", "line": 29},
                          {"class": "pkg.graph.DataType", "path": "pkg/graph.py", "line": 17},
                          {"class": "pkg.graph.DataType", "path": "pkg/graph.py", "line": 21}]}),
        "{err}"
    );
    assert_eq!(
        slots["pkg.passes.retarget"]["offer"],
        json!("list[DataType]")
    );
    let labels: Vec<&Value> = (report["runs"].as_array().unwrap().iter())
        .map(|r| &r["label"])
        .collect();
    assert!(labels.contains(&&json!("slot-trial")), "{labels:?}");
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    for line in [
        "the items of `Reference.children`, annotated `list[Any]` (replace_reference)",
        "annotate `Reference.children` as `list[DataModel | DataType]` (stored at \
         pkg/graph.py:17, :21, :29)",
        "annotate `Leaf.users` as `list[DataType]` (stored at pkg/graph.py:37)",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn each_read_of_an_any_slot_names_its_part_and_an_offer_only_where_the_trial_holds_it() {
    let p = Project::new("recommend_any_slot_reads");
    p.write("app/__init__.py", "");
    p.write(
        "app/other.py",
        "class Far:\n    def go(self) -> None:\n        pass\n\n\nclass Near:\n    def go(self) -> None:\n        pass\n",
    );
    p.write(
        "app/model.py",
        r#"import typing
from typing import Any

from app.other import Far as Faraway


class A:
    def go(self) -> None:
        pass


class B:
    def go(self) -> None:
        pass


GLOBAL: list[Any] = []


class Holder:
    items: list[Any]

    def __init__(self) -> None:
        self.items = []
        self.table: dict[str, Any] = {}
        self.keyed: dict[str, Any] = {}
        self.pairs: tuple[Any, ...] = ()
        self.objs: list[Any] = []
        self.far: list[Any] = []
        self.imported: list[Any] = []
        self.opaque: Any = None
        self.maybe: list[Any] | None = None
        self.anykeys: dict[Any, Any] = {}
        self.dotted: list[typing.Any] = []
        self.optional: list[Any | None] = []
        self.names: list[Any] = []
        self.mixed: dict[str, Any] = {}


    def opaque_call(self) -> Any:
        return None


class Sub(Holder):
    pass
"#,
    );
    p.write(
        "app/fill.py",
        r#"from app.model import A, B, Holder
from app.other import Far, Near


def fill(h: Holder, a: A, b: B, k: str, o: object, f: Far, n: Near) -> None:
    h.items.append(a)
    h.items.append(b)
    h.table[k] = a
    h.keyed["x"] = a
    h.keyed["y"] = b
    h.objs.append(o)
    h.far.append(f)
    h.far.append(n)
    h.imported.append(f)
    h.dotted.append(a)
    h.optional.append(a)
    h.names.append(k)
    h.mixed["x"] = a
    h.mixed[k] = b
"#,
    );
    p.write(
        "app/read.py",
        r#"from typing import Any

import app.model as m
from app.model import Holder, Sub


def each(h: Holder) -> None:
    for x in h.items:
        x.go()


def copied(h: Sub) -> None:
    for x in sorted(h.items):
        x.go()


def first(h: Holder) -> None:
    h.items[0].go()


def by_key(h: Holder, k: str) -> None:
    h.table[k].go()


def literal(h: Holder) -> None:
    h.keyed["x"].go()


def literal_open(h: Holder) -> None:
    h.table["z"].go()


def literal_mixed(h: Holder) -> None:
    h.mixed["x"].go()


def tupled(h: Holder) -> None:
    for x in h.pairs:
        x.go()


def objects(h: Holder) -> None:
    for x in h.objs:
        x.go()


def far(h: Holder) -> None:
    for x in h.far:
        x.go()


def imported(h: Holder) -> None:
    for x in h.imported:
        x.go()


def opaque(h: Holder) -> None:
    for x in h.opaque:
        x.go()


def maybe(h: Holder) -> None:
    for x in h.maybe:
        x.go()


def anykeys(h: Holder) -> None:
    for x in h.anykeys:
        x.go()


def dotted(h: Holder) -> None:
    for x in h.dotted:
        x.go()


def optional(h: Holder) -> None:
    for x in h.optional:
        x.go()


def names(h: Holder) -> None:
    for x in h.names:
        x.go()


def module_global() -> None:
    for x in m.GLOBAL:
        x.go()


def wrapped(h: Holder) -> None:
    for x in iter(h.items):
        x.go()


def local(xs: list[Any]) -> None:
    for x in xs:
        x.go()


def sliced(h: Holder) -> None:
    h.items[1:][0].go()


def comprehension(h: Holder) -> list[None]:
    return [x.go() for x in h.items]


def generator(h: Holder) -> list[None]:
    return list(x.go() for x in h.items)


def returned(h: Holder) -> None:
    y = h.opaque_call()
    y.go()
"#,
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    assert_follows_the_schema(&report);
    let slots = slots(&report);
    // Per function: the slot's holder, attribute, part, annotation and offer; `null` where the
    // receiver is no item of an attribute (a local, a module global, a slice, a call's result,
    // `iter(...)`, a generator expression's iterator, the keys of a dict).
    let shown = |s: &Value| {
        if s.is_null() {
            return json!(null);
        }
        let holder = s["holder"]
            .as_str()
            .unwrap()
            .trim_start_matches("app.model.");
        json!([
            holder,
            s["attribute"],
            s["part"],
            s["annotation"],
            s["offer"]
        ])
    };
    let got: BTreeMap<&str, Value> = (slots.iter())
        .map(|(f, s)| (&f["app.read.".len()..], shown(s)))
        .collect();
    let none = || json!(null);
    let expected: BTreeMap<&str, Value> = [
        ("anykeys", none()),
        (
            "by_key",
            json!([
                "Holder",
                "table",
                "values",
                "dict[str, Any]",
                "dict[str, A]"
            ]),
        ),
        (
            "comprehension",
            json!(["Holder", "items", "items", "list[Any]", "list[A | B]"]),
        ),
        // Annotated in the base class.
        (
            "copied",
            json!(["Sub", "items", "items", "list[Any]", "list[A | B]"]),
        ),
        (
            "dotted",
            json!(["Holder", "dotted", "items", "list[typing.Any]", "list[A]"]),
        ),
        (
            "each",
            json!(["Holder", "items", "items", "list[Any]", "list[A | B]"]),
        ),
        // `Near` would need an import in app/model.py.
        ("far", json!(["Holder", "far", "items", "list[Any]", null])),
        (
            "first",
            json!(["Holder", "items", "items", "list[Any]", "list[A | B]"]),
        ),
        ("generator.<locals>.<genexpr>", none()),
        // The name the module's import binds.
        (
            "imported",
            json!(["Holder", "imported", "items", "list[Any]", "list[Faraway]"]),
        ),
        (
            "literal",
            json!(["Holder", "keyed", "[\"x\"]", "dict[str, Any]", null]),
        ),
        // A literal key of a slot that also takes a computed key: no `TypedDict` candidate.
        (
            "literal_mixed",
            json!(["Holder", "mixed", "[\"x\"]", "dict[str, Any]", null]),
        ),
        (
            "literal_open",
            json!(["Holder", "table", "[\"z\"]", "dict[str, Any]", null]),
        ),
        ("local", none()),
        // No `Any` item type in the annotation to replace.
        ("maybe", json!(["Holder", "maybe", "items", null, null])),
        ("module_global", none()),
        (
            "names",
            json!(["Holder", "names", "items", "list[Any]", "list[str]"]),
        ),
        // `list[object]` changes nothing: the trial withholds it.
        (
            "objects",
            json!(["Holder", "objs", "items", "list[Any]", null]),
        ),
        (
            "optional",
            json!(["Holder", "optional", "items", null, null]),
        ),
        ("returned", none()),
        ("sliced", none()),
        ("tupled", json!(["Holder", "pairs", "items", null, null])),
        ("wrapped", none()),
    ]
    .into_iter()
    .collect();
    assert_eq!(got, expected, "{err}");
    // A withheld offer lists no stores; every key literal: a `TypedDict` candidate, with the
    // stores of every key; a computed key in the slot: none.
    let s = |f: &str| &slots[&format!("app.read.{f}")];
    assert_eq!(s("objects")["stores"], json!([]));
    assert_eq!(
        s("literal")["typed_dict"],
        json!([{"key": "x", "classes": ["app.model.A"]}, {"key": "y", "classes": ["app.model.B"]}])
    );
    assert_eq!(s("literal")["stores"].as_array().unwrap().len(), 2);
    assert_eq!(s("literal_open")["typed_dict"], json!(null));
    assert_eq!(s("literal_mixed")["typed_dict"], json!(null));
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    let line = "annotate `Holder.items` as `list[A | B]` (stored at app/fill.py:6, :7)";
    assert!(text.contains(line), "{text}");
    // The read through `Sub` names the class that writes the annotation, once.
    assert!(!text.contains("annotate `Sub.items`"), "{text}");
    // The text of a dict's parts, alone in a project so that its rows are among those shown.
    let p = Project::new("recommend_any_slot_keys");
    p.write(
        "app.py",
        r#"from typing import Any


class A:
    def go(self) -> None:
        pass


class Holder:
    def __init__(self) -> None:
        self.keyed: dict[str, Any] = {}
        self.table: dict[str, Any] = {}


def fill(h: Holder, a: A, k: str) -> None:
    h.keyed["x"] = a
    h.keyed["y"] = a
    h.table[k] = a


def literal(h: Holder) -> None:
    h.keyed["x"].go()


def by_key(h: Holder, k: str) -> None:
    h.table[k].go()
"#,
    );
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    for line in [
        "the value of `Holder.keyed[\"x\"]`, annotated `dict[str, Any]` (go)",
        "the values of `Holder.table`, annotated `dict[str, Any]` (go)",
        "`Holder.keyed` could be a `TypedDict` (\"x\": A, \"y\": A; stored at app.py:16, :17)",
        "annotate `Holder.table` as `dict[str, A]` (stored at app.py:18)",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

#[test]
fn an_offer_for_a_base_annotation_names_what_every_subclass_stores_and_a_computed_key_on_a_literal_keys_line_ends_the_typed_dict()
 {
    // `Left` and `Right` inherit `Base.items`; each stores a class of its own, and the reader
    // reads through `Left` only. `h.table` takes a literal and a computed key on one line.
    let p = Project::new("recommend_any_slot_family");
    p.write(
        "app.py",
        r#"from typing import Any


class A:
    def go(self) -> None:
        pass


class B:
    pass


class Base:
    def __init__(self) -> None:
        self.items: list[Any] = []


class Left(Base):
    pass


class Right(Base):
    pass


class Holder:
    def __init__(self) -> None:
        self.table: dict[str, Any] = {}


def fill(left: Left, right: Right, a: A, b: B) -> None:
    left.items.append(a)
    right.items.append(b)


def fill_table(h: Holder, a: A, b: B, k: str) -> None:
    h.table["x"] = a; h.table[k] = b


def each(left: Left) -> None:
    for item in left.items:
        item.go()


def each_right(right: Right) -> None:
    for item in right.items:
        item.go()


def literal(h: Holder) -> None:
    h.table["x"].go()
"#,
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    assert_follows_the_schema(&report);
    let listed = slots(&report);
    // The edit is to `Base`, so `Right`'s `B` is in it although the reader reads `Left`.
    assert_eq!(
        listed["app.each"],
        json!({"holder": "app.Left", "attribute": "items", "part": "items",
               "annotation": "list[Any]", "offer": "list[A | B]", "typed_dict": null,
               "stores": [{"class": "app.A", "path": "app.py", "line": 32},
                          {"class": "app.B", "path": "app.py", "line": 33}]}),
        "{err}"
    );
    let literal = &listed["app.literal"];
    assert_eq!(
        (&literal["part"], &literal["typed_dict"], &literal["stores"]),
        (&json!("[\"x\"]"), &json!(null), &json!([])),
        "{err}"
    );
    // Read through `Right` too: the same annotation, edited once in the trial and shown once.
    assert_eq!(
        listed["app.each_right"]["offer"],
        json!("list[A | B]"),
        "{err}"
    );
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    let line = "annotate `Base.items` as `list[A | B]` (stored at app.py:32, :33)";
    assert_eq!(text.matches(line).count(), 1, "{text}");
    assert!(!text.contains("TypedDict"), "{text}");
    // Literal keys only, past the keys the fact keeps for a slot: no candidate either.
    for (keys, candidate) in [(16, true), (17, false)] {
        let p = Project::new(&format!("recommend_any_slot_{keys}_keys"));
        let stores: String = (0..keys)
            .map(|i| format!("    h.many[\"k{i}\"] = a\n"))
            .collect();
        p.write(
            "app.py",
            &format!(
                "from typing import Any\n\n\nclass A:\n    def go(self) -> None:\n        pass\n\n\n\
                 class Holder:\n    def __init__(self) -> None:\n        self.many: dict[str, Any] = {{}}\n\n\n\
                 def fill(h: Holder, a: A) -> None:\n{stores}\n\ndef literal(h: Holder) -> None:\n    \
                 h.many[\"k0\"].go()\n"
            ),
        );
        let (_, report, err) = recommend_json(&p, &["--all"]);
        let found = slots(&report)["app.literal"]["typed_dict"]
            .as_array()
            .map(Vec::len);
        assert_eq!(found, candidate.then_some(keys), "{err}");
    }
}

#[test]
fn an_offer_edits_the_annotation_on_the_instance_parameter_and_quotes_a_class_body_annotation_read_before_its_classes()
 {
    // Each module: one `Holder` attribute read by `each`, its annotation written in a different
    // place. A class body evaluates its annotations when the class statement runs, unless the
    // module postpones them or the target Python defers them (3.14); a method's never are.
    let p = Project::new("recommend_any_slot_placement");
    let reader = "\n\ndef each(h: Holder) -> None:\n    for x in h.items:\n        x.go()\n";
    let classes = "class A:\n    def go(self) -> None:\n        pass\n\n\n";
    let late = "class Late:\n    def go(self) -> None:\n        pass\n\n\n";
    let modules = [
        // Another object's attribute annotated first, in a method of `Holder`.
        (
            "foreign",
            format!(
                "from typing import Any\n\n\n{classes}class Other:\n    def __init__(self) -> None:\n        \
                 self.items: list[Any] = []\n\n\nclass Holder:\n    def setup(self, other: Other) -> None:\n        \
                 other.items: list[Any] = []\n        self.items: list[object] = []\n\n\n\
                 def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
            ),
        ),
        // The instance parameter named `this`, after a staticmethod whose first parameter is not it.
        (
            "renamed",
            format!(
                "from typing import Any\n\n\n{classes}class Holder:\n    @staticmethod\n    \
                 def make(other: object) -> None:\n        other.items: list[object] = []\n\n    \
                 def __init__(this) -> None:\n        this.items: list[Any] = []\n\n\n\
                 def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
            ),
        ),
        (
            "early",
            format!(
                "from typing import Any\n\n\n{classes}class Holder:\n    items: list[Any] = []\n\n\n{late}\
                 def fill(h: Holder, a: A, b: Late) -> None:\n    h.items.append(a)\n    h.items.append(b)\n"
            ),
        ),
        (
            "bound",
            format!(
                "from typing import Any\n\n\n{classes}class Holder:\n    items: list[Any] = []\n\n\n\
                 def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
            ),
        ),
        (
            "method",
            format!(
                "from typing import Any\n\n\nclass Holder:\n    def __init__(self) -> None:\n        \
                 self.items: list[Any] = []\n\n\n{classes}def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
            ),
        ),
        (
            "postponed",
            format!(
                "from __future__ import annotations\n\nfrom typing import Any\n\n\nclass Holder:\n    \
                 items: list[Any] = []\n\n\n{classes}def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
            ),
        ),
        (
            "imported_below",
            "from typing import Any\n\n\nclass Holder:\n    items: list[Any] = []\n\n\n\
             from kinds import A  # noqa: E402\n\n\ndef fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
                .to_owned(),
        ),
        (
            "imported_above",
            "from typing import Any\n\nfrom kinds import A\n\n\nclass Holder:\n    items: list[Any] = []\n\n\n\
             def fill(h: Holder, a: A) -> None:\n    h.items.append(a)\n"
                .to_owned(),
        ),
    ];
    p.write("kinds.py", classes);
    for (module, text) in &modules {
        p.write(&format!("{module}.py"), &format!("{text}{reader}"));
    }
    let offers = |p: &Project| {
        let (_, report, err) = recommend_json(p, &["--all"]);
        assert_follows_the_schema(&report);
        let listed = slots(&report);
        let offers: BTreeMap<String, (Value, Value)> = (modules.iter())
            .map(|(module, _)| {
                let slot = &listed[&format!("{module}.each")];
                let found = (slot["annotation"].clone(), slot["offer"].clone());
                ((*module).to_owned(), found)
            })
            .collect();
        (offers, err)
    };
    let (found, err) = offers(&p);
    let expected: BTreeMap<String, (Value, Value)> = [
        ("foreign", "list[object]", "list[A]"),
        ("renamed", "list[Any]", "list[A]"),
        ("early", "list[Any]", "list[\"A | Late\"]"),
        ("bound", "list[Any]", "list[A]"),
        ("method", "list[Any]", "list[A]"),
        ("postponed", "list[Any]", "list[A]"),
        ("imported_below", "list[Any]", "list[\"A\"]"),
        ("imported_above", "list[Any]", "list[A]"),
    ]
    .into_iter()
    .map(|(m, a, o)| (m.to_owned(), (json!(a), json!(o))))
    .collect();
    assert_eq!(found, expected, "{err}");
    let (_, text, _) = p.heki(&["recommend", "--all"]);
    let line = "annotate `Holder.items` as `list[\"A | Late\"]` (stored at early.py:";
    assert!(text.contains(line), "{text}");
    // Python 3.14 defers every annotation: the names stay bare.
    p.write(
        "pyproject.toml",
        "[tool.heki]\ntarget-version = \"py314\"\n",
    );
    let (found, err) = offers(&p);
    assert_eq!(found["early"].1, json!("list[A | Late]"), "{err}");
    assert_eq!(found["imported_below"].1, json!("list[A]"), "{err}");
}

#[test]
fn an_offer_counts_a_class_default_and_none_comes_where_a_constructor_heki_does_not_see_binds() {
    // A class default is what an instance reads until it binds its own. A dataclass's generated
    // constructor and a library model's bind the fields to what the callers pass.
    let p = Project::new("recommend_any_slot_class_body");
    p.write(
        "app.py",
        r#"from abc import ABCMeta
from dataclasses import dataclass, field
from typing import Any

from pydantic import BaseModel


class A:
    def go(self) -> None:
        pass


class B:
    def go(self) -> None:
        pass


class Plain:
    filled: list[Any] = [B()]
    empty: list[Any] = []


class Owned:
    items: list[Any]

    def __init__(self) -> None:
        self.items = []


class Abstract(metaclass=ABCMeta):
    items: list[Any] = []


@dataclass
class Data:
    items: list[Any] = field(default_factory=list)


class Model(BaseModel):
    items: list[Any] = []


class Sub(Model):
    more: list[Any] = []


def fill(p: Plain, o: Owned, a: Abstract, d: Data, m: Model, s: Sub) -> None:
    p.filled.append(A())
    p.empty.append(A())
    o.items.append(A())
    a.items.append(A())
    d.items.append(A())
    m.items.append(A())
    s.more.append(A())


def each_filled(p: Plain) -> None:
    for x in p.filled:
        x.go()


def each_empty(p: Plain) -> None:
    for x in p.empty:
        x.go()


def each_owned(o: Owned) -> None:
    for x in o.items:
        x.go()


def each_abstract(a: Abstract) -> None:
    for x in a.items:
        x.go()


def each_data(d: Data) -> None:
    for x in d.items:
        x.go()


def each_model(m: Model) -> None:
    for x in m.items:
        x.go()


def each_sub(s: Sub) -> None:
    for x in s.more:
        x.go()
"#,
    );
    let (_, report, err) = recommend_json(&p, &[]);
    let slots = slots(&report);
    let got: BTreeMap<&str, Value> = (slots.iter())
        .map(|(f, s)| (f.as_str(), s["offer"].clone()))
        .collect();
    let want = BTreeMap::from([
        ("app.each_filled", json!("list[A | B]")),
        ("app.each_empty", json!("list[A]")),
        ("app.each_owned", json!("list[A]")),
        ("app.each_abstract", json!("list[A]")),
        ("app.each_data", Value::Null),
        ("app.each_model", Value::Null),
        ("app.each_sub", Value::Null),
    ]);
    assert_eq!(got, want, "{err}");
}

#[test]
fn an_offer_and_a_typed_dict_candidate_count_the_items_of_a_container_bound_to_the_attribute() {
    // `__init__` binds each attribute to a display or a copy, and `fill` adds `A` in place.
    let p = Project::new("recommend_any_slot_bound");
    p.write(
        "app.py",
        r#"from typing import Any


class A:
    def go(self) -> None:
        pass


class B:
    def go(self) -> None:
        pass


class Holder:
    def __init__(
        self,
        src: list[Any],
        given: list[Any],
        typed: list[B],
        base: dict[str, A],
        name: str,
    ) -> None:
        self.items: list[Any] = [B()]
        self.empty: list[Any] = []
        self.copied: list[Any] = list(src)
        self.table: dict[str, Any] = {"x": B()}
        self.mixed: dict[str, Any] = {"x": A(), **base}
        self.named: dict[str, Any] = {"x": A(), name: A()}
        self.opts: dict[str, Any] = {}
        self.given = given
        self.typed: list[Any] = typed


def fill(h: Holder, name: str) -> None:
    h.items.append(A())
    h.empty.append(A())
    h.copied.append(A())
    h.table["y"] = A()
    h.mixed["x"] = A()
    h.opts["x"] = A()
    h.opts.setdefault(name)
    h.given.append(A())
    h.typed.append(A())
    for x in h.items:
        h.items.append(x)
    h.items = [x for x in h.items if x]


def each(h: Holder) -> None:
    for x in h.items:
        x.go()


def each_empty(h: Holder) -> None:
    for x in h.empty:
        x.go()


def each_copied(h: Holder) -> None:
    for x in h.copied:
        x.go()


def key(h: Holder) -> None:
    h.table["x"].go()


def key_mixed(h: Holder) -> None:
    h.mixed["x"].go()


def key_named(h: Holder) -> None:
    h.named["x"].go()


def key_opts(h: Holder) -> None:
    h.opts["x"].go()


def each_given(h: Holder) -> None:
    for x in h.given:
        x.go()


def each_typed(h: Holder) -> None:
    for x in h.typed:
        x.go()
"#,
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    assert_follows_the_schema(&report);
    let listed = slots(&report);
    // Per function: the offer, the `TypedDict` candidate, and the stores as `[class, line]`.
    let found: BTreeMap<&str, Value> = (listed.iter())
        .map(|(function, s)| {
            let stores: Vec<Value> = (s["stores"].as_array().unwrap().iter())
                .map(|s| json!([s["class"], s["line"]]))
                .collect();
            let row = json!([s["offer"], s["typed_dict"], stores]);
            (function.as_str(), row)
        })
        .collect();
    let expected = BTreeMap::from([
        // The `B` of the display is in the list as well as the `A` appended, and the items
        // `fill` reads from the list and stores again add nothing.
        (
            "app.each",
            json!(["list[A | B]", null, [["app.A", 35], ["app.B", 23]]]),
        ),
        // A copy of a list heki cannot type: what it holds is unknown, so no offer.
        ("app.each_copied", json!([null, null, []])),
        ("app.each_empty", json!(["list[A]", null, [["app.A", 36]]])),
        // A parameter of no item class: the callers may pass anything, so no offer.
        ("app.each_given", json!([null, null, []])),
        // A parameter's declared items count, with what `fill` appends.
        (
            "app.each_typed",
            json!(["list[A | B]", null, [["app.A", 43], ["app.B", 31]]]),
        ),
        // The display's literal key is a key of the candidate.
        (
            "app.key",
            json!([null,
                   [{"key": "x", "classes": ["app.B"]}, {"key": "y", "classes": ["app.A"]}],
                   [["app.B", 26], ["app.A", 38]]]),
        ),
        // A display unpacking another dict adds keys heki does not list: no candidate.
        ("app.key_mixed", json!([null, null, []])),
        // A display with a key that is no literal adds keys heki does not list: no candidate.
        ("app.key_named", json!([null, null, []])),
        // `setdefault` with a key that is no literal adds a key and a `None` value: no candidate.
        ("app.key_opts", json!([null, null, []])),
    ]);
    assert_eq!(found, expected, "{err}");
}

#[test]
fn an_offer_takes_nothing_from_a_list_rebuilt_from_its_own_items_and_the_keys_of_a_dict() {
    // `prune` rebinds the list to a comprehension over its own items, `collect` binds another
    // list to one over the keys of a dict attribute.
    let p = Project::new("recommend_any_slot_rebuilt");
    p.write(
        "app.py",
        r#"from typing import Any


class A:
    def go(self) -> None:
        pass


class B:
    def go(self) -> None:
        pass


class Holder:
    def __init__(self) -> None:
        self.items: list[Any] = [B()]
        self.table: dict[str, Any] = {"x": A()}
        self.names: list[Any] = []

    def prune(self) -> None:
        self.items = [x for x in self.items if x]

    def collect(self) -> None:
        self.names = [k for k in self.table]


def each(h: Holder) -> None:
    for x in h.items:
        x.go()


def each_name(h: Holder) -> None:
    for x in h.names:
        x.upper()
"#,
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    assert_follows_the_schema(&report);
    let listed = slots(&report);
    let found: BTreeMap<&str, Value> = (listed.iter())
        .map(|(function, s)| {
            let stores: Vec<Value> = (s["stores"].as_array().unwrap().iter())
                .map(|s| json!([s["class"], s["line"]]))
                .collect();
            (function.as_str(), json!([s["offer"], stores]))
        })
        .collect();
    let expected = BTreeMap::from([
        // The items `prune` keeps are the `B` already in the list: no store of its own.
        ("app.each", json!(["list[B]", [["app.B", 16]]])),
        // Iterating a dict gives its keys, not the values it holds.
        (
            "app.each_name",
            json!(["list[str]", [["builtins.str", 24]]]),
        ),
    ]);
    assert_eq!(found, expected, "{err}");
}

#[test]
fn an_offer_counts_what_the_function_adds_to_a_display_it_binds_and_not_the_slots_own_items() {
    // `__init__` fills each list through a local name, before or after binding it; `keep` binds
    // a comprehension over the slot's own items, `remap` one adding a new class, and `copy` one
    // over another attribute's items.
    let p = Project::new("recommend_any_slot_alias");
    p.write(
        "app.py",
        r#"from typing import Any


class A:
    def go(self) -> None:
        pass


class B:
    def go(self) -> None:
        pass


class Holder:
    def __init__(self, src: list[Any]) -> None:
        items: list[Any] = []
        items.append(A())
        self.before: list[Any] = items
        later: list[Any] = []
        self.after: list[Any] = later
        later.append(B())
        unknown: list[Any] = []
        unknown.append(src[0])
        self.unknown: list[Any] = unknown
        self.kept: list[Any] = [A()]
        self.mapped: list[Any] = []
        self.copied: list[Any] = []

    def keep(self) -> None:
        self.kept = [x for x in self.kept if x]

    def remap(self) -> None:
        self.mapped = [B() for _ in self.kept]

    def copy(self) -> None:
        self.copied = [x for x in self.kept]


def each_before(h: Holder) -> None:
    for x in h.before:
        x.go()


def each_after(h: Holder) -> None:
    for x in h.after:
        x.go()


def each_unknown(h: Holder) -> None:
    for x in h.unknown:
        x.go()


def each_kept(h: Holder) -> None:
    for x in h.kept:
        x.go()


def each_mapped(h: Holder) -> None:
    for x in h.mapped:
        x.go()


def each_copied(h: Holder) -> None:
    for x in h.copied:
        x.go()
"#,
    );
    let (_, report, err) = recommend_json(&p, &["--all"]);
    assert_follows_the_schema(&report);
    // Per function: the offer and the stores as `[class, line]`.
    let found: BTreeMap<String, Value> = (slots(&report).into_iter())
        .map(|(function, s)| {
            let stores: Vec<Value> = (s["stores"].as_array().unwrap().iter())
                .map(|s| json!([s["class"], s["line"]]))
                .collect();
            (function, json!([s["offer"], stores]))
        })
        .collect();
    let expected = BTreeMap::from([
        (
            "app.each_after".to_owned(),
            json!(["list[B]", [["app.B", 21]]]),
        ),
        (
            "app.each_before".to_owned(),
            json!(["list[A]", [["app.A", 17]]]),
        ),
        // An item of `kept` is no class heki knows outside `kept`.
        ("app.each_copied".to_owned(), json!([null, []])),
        (
            "app.each_kept".to_owned(),
            json!(["list[A]", [["app.A", 25]]]),
        ),
        (
            "app.each_mapped".to_owned(),
            json!(["list[B]", [["app.B", 33]]]),
        ),
        // An item of no class heki knows leaves the list open.
        ("app.each_unknown".to_owned(), json!([null, []])),
    ]);
    assert_eq!(found, expected, "{err}");
}
