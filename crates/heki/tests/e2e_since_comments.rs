//! `heki check --since <ref>` and the suppression comments the code had at the ref: one that
//! moved, was indented, or stands on an edited line is no report, and a new one is.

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

/// A repository whose `HEAD` holds `text` as `app.py`.
fn committed(name: &str, text: &str) -> Project {
    let p = Project::new(&format!("since_comments_{name}"));
    p.write("app.py", text);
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
    let mut notes = (stderr.lines()).filter(|line| line.contains("in the changed code were there"));
    let note = format!(
        "note: {old} report(s) in the changed code were there at `HEAD` and do not fail this run"
    );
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
fn a_comment_of_the_one_function_of_a_file_is_that_function_s() {
    // The file ends with the function, without a line break.
    let p = committed("one_function", "def f(t):  # noqa: ARG001\n    return 3");
    p.write("app.py", "def g(t):  # noqa: ARG001\n    return 3");
    shows(&p, &[("app.py:1:12", "# noqa: ARG001")], 0);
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

#[test]
fn the_reports_on_heki_s_own_comments_are_compared_too() {
    let p = committed("own", "def f(a):\n    return a.b  # heki: ignore[EFF101]\n");
    p.write(
        "heki.toml",
        "[lint]\ninline-suppressions = \"allow\"\nreport-unused-suppressions = true\n",
    );
    let indented = "def f(a):\n    if a:\n        return a.b  # heki: ignore[EFF101]\n";
    p.write("app.py", indented);
    shows(&p, &[], 1);
    // `--fix` leaves the old unused one, as it leaves every report the base had.
    let (code, _, stderr) = p.heki(&["check", "--since", "HEAD", "--fix"]);
    assert_eq!((code, p.read("app.py").as_str()), (0, indented), "{stderr}");
}
