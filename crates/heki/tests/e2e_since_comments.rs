//! `heki check --since <ref>` and suppression comments. Without a setting only those that silence
//! heki are reports. Under `deny = "all"` one for other tools that the code had at the ref and that
//! moved, was indented, or stands on an edited line is no report, and a new one is. One that heki
//! obeys is a report on every changed line, as it can hide a new report.

mod common;

use common::Project;
use std::process::Command;

fn git(p: &Project, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(&p.dir)
        .output()
        .expect("run git");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {stderr}");
}

/// Denies the comments of every tool.
const DENY_ALL: &str = "[lint]\ninline-suppressions = { deny = \"all\" }\n";

/// A repository whose `HEAD` holds `text` as `app.py` and denies the comments of every tool.
fn committed(name: &str, text: &str) -> Project {
    let p = Project::new(&format!("since_comments_{name}"));
    p.write("app.py", text).write("heki.toml", DENY_ALL);
    git(&p, &["init", "-b", "main"]);
    git(&p, &["add", "-A"]);
    git(&p, &["commit", "-m", "initial"]);
    p
}

/// `heki check --since HEAD` prints `reports`, each a place and the comment there, and says on
/// stderr that `HEAD` had `old` others.
#[track_caller]
fn shows(p: &Project, reports: &[(&str, &str)], old: usize) {
    let (code, stdout, stderr) =
        p.heki(&["check", "--since", "HEAD", "--output-format", "concise"]);
    assert_eq!(code, i32::from(!reports.is_empty()), "{stdout}{stderr}");
    let shown: Vec<(&str, &str)> = (stdout.lines())
        .map(|line| {
            let (place, message) = line.split_once(": inline-suppression [error] `").unwrap();
            (place, message.split('`').next().unwrap())
        })
        .collect();
    assert_eq!(shown, reports, "{stderr}");
    let mut notes = (stderr.lines()).filter(|line| line.contains("report(s) were there at"));
    let note = format!("note: {old} report(s) were there at `HEAD` and do not fail this run");
    assert_eq!(notes.next(), (old > 0).then_some(note.as_str()), "{stderr}");
}

#[test]
fn a_comment_that_moved_with_its_line_is_no_report() {
    let load =
        "def load(path):\n    import yaml  # type: ignore[import-untyped]\n    return yaml\n";
    let p = committed("indented", load);
    let indented = "def load(path):\n    if path:\n        import yaml  # type: ignore[import-untyped]\n        return yaml\n";
    p.write("app.py", indented);
    shows(&p, &[], 1);

    // The line changed beside its comment, which is written with other blanks.
    let edited =
        "def load(path):\n    import yaml as y  #type:ignore[import-untyped]\n    return y\n";
    p.write("app.py", edited);
    shows(&p, &[], 1);

    // Another one on the same edit is new.
    let two = indented.replace(
        "return yaml",
        "return yaml.load()  # type: ignore[no-any-return]",
    );
    p.write("app.py", &two);
    shows(&p, &[("app.py:4:29", "# type: ignore[no-any-return]")], 1);
}

#[test]
fn a_directive_added_behind_an_old_one_is_the_new_one() {
    let guarded = |comment: &str| {
        format!(
            "def run(job):\n    try:\n        job()\n    except Exception:  {comment}\n        return None\n"
        )
    };
    let p = committed("behind", &guarded("# noqa: BLE001"));
    p.write("app.py", &guarded("# noqa: BLE001  # nosec B110"));
    shows(&p, &[("app.py:4:40", "# nosec B110")], 1);
    // A code more in the list makes the comment another one.
    p.write("app.py", &guarded("# noqa: BLE001, S110"));
    shows(&p, &[("app.py:4:24", "# noqa: BLE001, S110")], 0);
}

#[test]
fn comments_are_counted_in_their_function_and_outside_functions_in_the_file() {
    let text = |first: &str, one: &str, returned: &str, two: &str| {
        format!(
            "import os\nimport sys{first}\n\n\ndef one(a):\n    x = a.b{one}\n    return x{returned}\n\n\ndef two(a):\n    return a.c{two}\n"
        )
    };
    let (ignore, unused) = ("  # type: ignore", "  # noqa: F401");
    let p = committed("counted", &text(unused, ignore, "", ""));
    // On another statement of the function, and on another import of the file.
    let moved = text("", "", ignore, "").replace("import os\n", "import os  # noqa: F401\n");
    p.write("app.py", &moved);
    shows(&p, &[], 2);

    // One more in the function is new, and one that went to another function is.
    p.write("app.py", &text(unused, ignore, ignore, ""));
    shows(&p, &[("app.py:7:15", "# type: ignore")], 0);
    p.write("app.py", &text(unused, "", "", ignore));
    shows(&p, &[("app.py:11:17", "# type: ignore")], 0);

    // The file moves with its comments, and another file has none of them.
    let renamed = text(unused, ignore, "", "").replace("a.b", "a.name");
    git(&p, &["mv", "app.py", "renamed.py"]);
    p.write("renamed.py", &renamed);
    shows(&p, &[], 1);
    p.write("other.py", "import sys  # noqa: F401\n");
    shows(&p, &[("other.py:1:13", "# noqa: F401")], 1);
}

#[test]
fn a_comment_that_names_a_renamed_module_is_compared_as_text() {
    let text = |value: u32, code: &str| {
        format!(
            "x = {value}  # type: ignore[{code}]\n\n\ndef foo():\n    \"\"\"Return the value of the module.\"\"\"\n    return x\n"
        )
    };
    let p = committed("module_name", &text(1, "app.foo"));
    git(&p, &["mv", "app.py", "new.py"]);
    p.write("new.py", &text(2, "app.foo"));
    shows(&p, &[], 1);
    p.write("new.py", &text(2, "new.foo"));
    shows(&p, &[("new.py:1:8", "# type: ignore[new.foo]")], 0);
}

#[test]
fn a_comment_that_comes_to_hold_for_the_lines_below_it_is_new() {
    let p = committed(
        "below",
        "def f(a):\n    x = a.b  # pylint: disable=no-member\n    return x\n",
    );
    p.write(
        "app.py",
        "def f(a):\n    # pylint: disable=no-member\n    x = a.b\n    return x\n",
    );
    shows(&p, &[("app.py:2:5", "# pylint: disable=no-member")], 0);
}

#[test]
fn a_comment_that_comes_to_hold_for_the_whole_file_is_new() {
    let p = committed("whole_file", "import a  # type: ignore\n\nprint(a.b)\n");
    p.write("app.py", "# type: ignore\nimport a\n\nprint(a.b)\n");
    shows(&p, &[("app.py:1:1", "# type: ignore")], 0);
    // It is the same one while it stays there.
    git(&p, &["commit", "-am", "whole file"]);
    p.write("app.py", "# type:ignore\nimport a\n\nprint(a.b)\n");
    shows(&p, &[], 1);
}

/// A repository with `config` whose `HEAD` waits nowhere, and whose working tree calls
/// `time.sleep` in a coroutine, on a line with the same `comment` in both.
fn sleeps_under(name: &str, config: &str, comment: &str) -> Project {
    let handler = |value: &str| {
        format!(
            "import time\n\n\nasync def handler(x):\n    y = {value}  {comment}\n    return y\n"
        )
    };
    let p = committed(name, &handler("x"));
    p.write("heki.toml", config);
    p.write("app.py", &handler("time.sleep(5)"));
    p
}

#[test]
fn an_old_comment_that_heki_obeys_is_reported_on_a_changed_line() {
    // Each of them hides the new blocking call.
    for (n, comment) in [
        "# noqa",
        "# heki: ignore[EFF101]",
        "# heki: ignore",
        "# noqa: EFF101",
        "# noqa: BLE001, async-blocking-call",
        "# noqa: *",
    ]
    .into_iter()
    .enumerate()
    {
        for config in ["", DENY_ALL] {
            let p = sleeps_under(&format!("obeyed_{n}"), config, comment);
            shows(&p, &[("app.py:5:24", comment)], 0);
        }
    }
    // One for other tools alone hides none of heki's reports.
    for (n, comment) in ["# type: ignore", "# noqa: BLE001"].into_iter().enumerate() {
        let p = sleeps_under(&format!("others_{n}"), DENY_ALL, comment);
        let (code, stdout, stderr) =
            p.heki(&["check", "--since", "HEAD", "--output-format", "concise"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert!(stdout.starts_with("app.py:5:9: EFF101 [error]"), "{stdout}");
        assert!(!stdout.contains("inline-suppression"), "{stdout}");
        // With a call that heki does not report, nothing is left.
        p.write(
            "app.py",
            &p.read("app.py").replace("time.sleep(5)", "time.time()"),
        );
        shows(&p, &[], 1);
    }
}

#[test]
fn of_two_comments_on_a_line_the_one_heki_obeys_is_reported() {
    let both = "# noqa  # type: ignore";
    shows(
        &sleeps_under("both", DENY_ALL, both),
        &[("app.py:5:24", "# noqa")],
        1,
    );
    let both = "# type: ignore  # heki: ignore[EFF101]";
    let p = sleeps_under("both_turned", DENY_ALL, both);
    shows(&p, &[("app.py:5:40", "# heki: ignore[EFF101]")], 1);
}

#[test]
fn an_old_comment_that_heki_obeys_is_reported_under_every_policy() {
    // The policy denies the linters' part of the comment, and heki obeys it all the same.
    let linters = "[lint]\ninline-suppressions = { deny = [\"linters\"] }\n";
    let p = sleeps_under("linters", linters, "# noqa");
    shows(&p, &[("app.py:5:24", "# noqa")], 0);

    // The other two reports on heki's comments are reports on a changed line too.
    let reported = |p: &Project, report: &str| {
        let (code, stdout, stderr) =
            p.heki(&["check", "--since", "HEAD", "--output-format", "concise"]);
        assert_eq!(code, 1, "{stdout}{stderr}");
        assert!(stdout.starts_with(report), "{stdout}");
    };
    let allowed = "[lint]\ninline-suppressions = \"allow\"\n";
    let codes = format!("{allowed}require-suppression-codes = true\n");
    let p = sleeps_under("without_code", &codes, "# heki: ignore");
    reported(&p, "app.py:5:24: suppression-without-code [error]");
    let p = committed(
        "unused",
        "def f(a):\n    return a.b  # heki: ignore[EFF101]\n",
    );
    p.write(
        "heki.toml",
        &format!("{allowed}report-unused-suppressions = true\n"),
    );
    let indented = "def f(a):\n    if a:\n        return a.b  # heki: ignore[EFF101]\n";
    p.write("app.py", indented);
    reported(&p, "app.py:3:21: unused-suppression [error]");
    let (code, _, stderr) = p.heki(&["check", "--since", "HEAD", "--fix"]);
    let fixed = "def f(a):\n    if a:\n        return a.b\n";
    assert_eq!((code, p.read("app.py").as_str()), (0, fixed), "{stderr}");
}

/// One comment of each kind on an added line: for other tools, for heki, and a bare `# noqa`, which
/// is both.
const ADDED: &str = "\
import time


async def handler(a):
    x = a.b  # type: ignore
    x = a.c  # noqa: E501
    x = a.d  # pylint: disable=no-member
    x = a.e  # pragma: no cover
    x = a.f  # noqa
    time.sleep(1)  # noqa
    x = a.g  # noqa: EFF101
    x = a.h  # heki: ignore
    time.sleep(1)  # heki: ignore[EFF101]
    return x
";

#[test]
fn a_new_comment_for_other_tools_passes_unless_the_configuration_denies_it() {
    let own = [
        ("app.py:10:20", "# noqa"),
        ("app.py:11:14", "# noqa: EFF101"),
        ("app.py:12:14", "# heki: ignore"),
        ("app.py:13:20", "# heki: ignore[EFF101]"),
    ];
    let others = [
        ("app.py:5:14", "# type: ignore"),
        ("app.py:6:14", "# noqa: E501"),
        ("app.py:7:14", "# pylint: disable=no-member"),
        ("app.py:8:14", "# pragma: no cover"),
        ("app.py:9:14", "# noqa"),
    ];
    let every = [&others[..], &own[..]].concat();
    let p = committed("added", "x = 1\n");
    p.write("app.py", ADDED);
    for (setting, denied) in [
        ("", &own[..]),
        ("\"report\"", &own),
        ("{ deny = [\"heki\"] }", &own),
        (
            "{ deny = [\"heki\", \"type-checkers\"] }",
            &[&others[..1], &own].concat(),
        ),
        ("{ deny = \"all\" }", &every),
        ("\"allow\"", &[]),
    ] {
        let set = format!("[lint]\ninline-suppressions = {setting}\n");
        p.write("heki.toml", if setting.is_empty() { "" } else { &set });
        shows(&p, denied, 0);
    }
}

/// A bare `# noqa` hides a report of heki only where the run would show one.
#[test]
fn a_bare_noqa_is_heki_s_only_where_it_hides_a_report_of_the_run() {
    // `OPT121` runs only when it is selected.
    let front_insert = "def f(n: int) -> list[int]:\n    out: list[int] = []\n    for i in range(n):\n        out.insert(0, i)  # noqa\n    return out\n";
    let p = committed("opt_in", "x = 1\n");
    p.write("app.py", front_insert).write("heki.toml", "");
    shows(&p, &[], 0);
    p.write("heki.toml", "[lint]\nextend-select = [\"OPT121\"]\n");
    shows(&p, &[("app.py:4:27", "# noqa")], 0);

    for config in [
        "[lint]\nignore = [\"EFF101\"]\n",
        "[lint.per-file-ignores]\n\"app.py\" = [\"EFF101\"]\n",
    ] {
        shows(&sleeps_under("ignored_rule", config, "# noqa"), &[], 0);
    }

    // A heuristic report the run withholds, and shows when asked to.
    let p = committed("withheld", "x = 1\n");
    p.write(
        "app.py",
        "import time\n\n\nasync def handler(delay):\n    time.sleep(delay)  # noqa\n",
    );
    p.write("heki.toml", "");
    shows(&p, &[], 0);
    p.write("heki.toml", "[lint]\nheuristic = true\n");
    shows(&p, &[("app.py:5:24", "# noqa")], 0);
}
