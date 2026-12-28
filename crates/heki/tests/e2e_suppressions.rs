//! Reports on suppression comments and baseline entries (`lint.report-unused-suppressions`,
//! `lint.require-suppression-codes`), and the output format `heki check` picks in GitHub Actions.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri};
use serde_json::{Value, json};

const UNUSED: &str = "[tool.heki.lint]\nreport-unused-suppressions = true\n";
const CODES_REQUIRED: &str = "[tool.heki.lint]\nrequire-suppression-codes = true\n";
const EXACT: &str = "[tool.heki.lint]\nbaseline-exact = true\n";

/// A blocking call in `async def` (`EFF101`, exact and on by default) under each kind of
/// suppression.
const SUPPRESSED: &str = "\
import time


async def handler():
    time.sleep(1)  # heki: ignore[EFF101]
    a = 1  # heki: ignore[EFF101, EFF105]
    b = 2  # noqa: F401, EFF101
    c = 3  # noqa
    d = 4  # heki: ignore
    e = 5  # heki: ignore[EFF101]  # type: ignore
    # heki: ignore[async-blocking-call]
    return a + b + c + d + e
";

/// `SUPPRESSED` after `--fix` with `report-unused-suppressions`: the codes that suppressed
/// nothing are gone, `EFF105` (an opt-in rule that did not run) and Ruff's codes stay.
const FIXED: &str = "\
import time


async def handler():
    time.sleep(1)  # heki: ignore[EFF101]
    a = 1  # heki: ignore[EFF105]
    b = 2  # noqa: F401
    c = 3  # noqa
    d = 4  # heki: ignore
    e = 5  # type: ignore
    return a + b + c + d + e
";

fn project(name: &str, config: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{config}"),
    );
    p.write("a.py", source);
    p
}

fn json_reports(stdout: &str) -> Vec<Value> {
    serde_json::from_str(stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

/// `(line, code, target)` of each report.
fn found(reports: &[Value]) -> Vec<(u64, &str, &str)> {
    reports
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap(),
                d["target"].as_str().unwrap(),
            )
        })
        .collect()
}

#[test]
fn codes_that_suppressed_nothing_are_reported_only_when_asked() {
    let p = project("unused_off", "", SUPPRESSED);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(json_reports(&stdout).is_empty(), "{stdout}");

    let p = project("unused_on", UNUSED, SUPPRESSED);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    // Not reported: a code that suppressed a report (line 5), a rule that did not run (`EFF105`),
    // another tool's code (`F401`), and the bare forms.
    assert_eq!(
        found(&reports),
        [
            (6, "unused-suppression", "EFF101"),
            (7, "unused-suppression", "EFF101"),
            (10, "unused-suppression", "EFF101"),
            (11, "unused-suppression", "async-blocking-call"),
        ],
        "{stdout}"
    );
    let first = &reports[0];
    assert_eq!(first["rule_slug"], "report-unused-suppressions");
    assert_eq!(first["severity"], "error");
    assert_eq!(first["column"], 12);
    assert_eq!(first["qualname"], "handler");
    assert_eq!(
        first["message"],
        "No `EFF101` report on this line to suppress"
    );
    assert_eq!(first["help"], "remove `EFF101` from the suppression");
    assert_eq!(reports[2]["help"], "remove the suppression");

    let (_, concise, _) = p.heki(&["check", "--output-format", "concise"]);
    assert!(
        concise.contains(
            "a.py:6:12: unused-suppression [error] No `EFF101` report on this line to suppress"
        ),
        "{concise}"
    );
}

/// A suppression comment is reported in the innermost function whose lines hold it, whether the
/// definitions nest or share a line, and at module level when none does.
#[test]
fn an_unused_suppression_is_reported_in_the_innermost_function() {
    let source = "\
x = 1  # heki: ignore[EFF101]
def outer():
    a = 1  # heki: ignore[EFF101]
    def inner():
        b = 2  # heki: ignore[EFF101]
        def innermost():
            c = 3  # heki: ignore[EFF101]
    d = 4  # heki: ignore[EFF101]
class K:
    def m(self):
        e = 5  # heki: ignore[EFF101]
";
    let p = project("unused_nested", UNUSED, source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    let owners: Vec<(u64, &str)> = (reports.iter())
        .map(|d| (d["line"].as_u64().unwrap(), d["qualname"].as_str().unwrap()))
        .collect();
    assert_eq!(
        owners,
        [
            (1, "<module>"),
            (3, "outer"),
            (5, "outer.<locals>.inner"),
            (7, "outer.<locals>.inner.<locals>.innermost"),
            (8, "outer"),
            (11, "K.m"),
        ],
        "{stdout}"
    );
}

#[test]
fn only_codes_of_rules_that_ran_on_the_file_are_judged() {
    // `--select` leaves `EFF101` off; `per-file-ignores` turns it off in `a.py`; an opt-in rule
    // (`EFF117`) runs only when selected, so `--heuristic` alone does not run it.
    let p = project("unused_ran", UNUSED, SUPPRESSED);
    let (code, stdout, _) = p.heki(&["check", "--select", "DATA101", "--output-format", "json"]);
    assert_eq!((code, json_reports(&stdout).len()), (0, 0), "{stdout}");
    let p = project(
        "unused_per_file",
        &format!("{UNUSED}per-file-ignores = {{ \"a.py\" = [\"EFF101\"] }}\n"),
        SUPPRESSED,
    );
    let (code, stdout, _) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!((code, json_reports(&stdout).len()), (0, 0), "{stdout}");
    let p = project(
        "unused_heuristic",
        UNUSED,
        "def f(xs):\n    return [x for x in xs]  # heki: ignore[EFF117]\n",
    );
    let (code, stdout, _) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!((code, json_reports(&stdout).len()), (0, 0), "{stdout}");
    let (code, stdout, _) = p.heki(&["check", "--heuristic", "--output-format", "json"]);
    assert_eq!((code, json_reports(&stdout).len()), (0, 0), "{stdout}");
    let (code, stdout, _) = p.heki(&[
        "check",
        "--extend-select",
        "EFF117",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 1);
    assert_eq!(
        found(&json_reports(&stdout)),
        [(2, "unused-suppression", "EFF117")]
    );
}

#[test]
fn fix_removes_unused_codes_only_when_asked() {
    let p = project("unused_fix_off", "", SUPPRESSED);
    let (code, _, stderr) = p.heki(&["check", "--fix"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("a.py"), SUPPRESSED);

    let p = project("unused_fix_on", UNUSED, SUPPRESSED);
    let (_, diff, _) = p.heki(&["check", "--diff"]);
    for line in [
        "-    # heki: ignore[async-blocking-call]\n",
        "+    b = 2  # noqa: F401\n",
    ] {
        assert!(diff.contains(line), "{diff}");
    }
    assert_eq!(p.read("a.py"), SUPPRESSED);
    let (code, _, stderr) = p.heki(&["check", "--fix"]);
    assert!(
        stderr.contains("Fixed 4 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("a.py"), FIXED);
}

/// Notes after a `# noqa:` list. Ruff ends the list at the first word that is not a code, so a
/// note stays as written, and a rule code inside a note is no code of the list. Codes written
/// together (`F401F841`) are codes of the list, as Ruff reads them.
const NOTED: &str = "\
async def handler():
    a = 1  # noqa: F401, EFF101 kept for side effects
    b = 2  # noqa: EFF101, F401 re-export
    c = 3  # noqa: F401 EFF101 E501,because
    d = 4  # noqa: F401 re-export
    e = 5  # noqa: E501 see EFF101
    f = 6  # noqa: EFF101 kept for side effects
    g = 7  # noqa: async-blocking-call, F401 kept
    h = 8  # noqa: EFF101, F401F841 because F401
    return a + b + c + d + e + f + g + h
";

const NOTED_FIXED: &str = "\
async def handler():
    a = 1  # noqa: F401 kept for side effects
    b = 2  # noqa: F401 re-export
    c = 3  # noqa: F401, E501,because
    d = 4  # noqa: F401 re-export
    e = 5  # noqa: E501 see EFF101
    f = 6
    g = 7  # noqa: F401 kept
    h = 8  # noqa: F401F841 because F401
    return a + b + c + d + e + f + g + h
";

#[test]
fn fix_keeps_the_note_after_a_noqa_list_as_ruff_reads_it() {
    let p = project("unused_fix_note", UNUSED, NOTED);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found(&json_reports(&stdout)),
        [
            (2, "unused-suppression", "EFF101"),
            (3, "unused-suppression", "EFF101"),
            (4, "unused-suppression", "EFF101"),
            (7, "unused-suppression", "EFF101"),
            (8, "unused-suppression", "async-blocking-call"),
            (9, "unused-suppression", "EFF101"),
        ],
        "{stdout}"
    );
    let (_, _, stderr) = p.heki(&["check", "--fix"]);
    assert!(
        stderr.contains("Fixed 6 issue(s) in 1 file(s)."),
        "{stderr}"
    );
    assert_eq!(p.read("a.py"), NOTED_FIXED);
    let (code, _, stderr) = p.heki(&["check"]);
    assert_eq!(code, 0, "{stderr}");
}

/// The words after the first one that is not a code are a note: a rule named there suppresses
/// nothing, and a list that starts with a note names no rule.
#[test]
fn a_rule_named_in_a_noqa_note_suppresses_nothing() {
    let source = "\
import time


async def handler():
    time.sleep(1)  # noqa: E501 see EFF101
    time.sleep(2)  # noqa: E501 EFF101 because
    time.sleep(3)  # noqa: re-export EFF101
    time.sleep(4)  # noqa: E501, async-blocking-call re-export
";
    let p = project("noqa_note_suppresses", "", source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let lines: Vec<u64> = json_reports(&stdout)
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [5, 7], "{stdout}");
}

/// Ruff rejects a whole `# noqa:` list when the first word that is no code opens as one does
/// (uppercase letters, then a digit), so the codes before it suppress nothing either. A word that
/// does not open as a code ends the list as a note.
#[test]
fn a_noqa_list_with_a_malformed_code_suppresses_nothing() {
    let source = "\
import time


async def handler():
    time.sleep(1)  # noqa: EFF101, F401abc
    time.sleep(2)  # noqa: EFF101 E501x
    time.sleep(3)  # noqa: EFF101F
    time.sleep(4)  # noqa: EFF101, Fx1
    time.sleep(5)  # noqa: EFF101 because F401abc
";
    let p = project("noqa_malformed_code", "", source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let lines: Vec<u64> = json_reports(&stdout)
        .iter()
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [5, 6, 7], "{stdout}");
}

/// What follows `noqa` is read as Ruff reads it: a note after a blank leaves the comment bare,
/// blanks may come before the colon of a list, and another word right after `noqa` (line 9) or a
/// list without a code (line 10) suppresses nothing. The reports on the comments and the hidden
/// reports read them the same way.
#[test]
fn a_noqa_with_a_note_is_bare_and_blanks_may_come_before_its_colon() {
    let source = "\
import time


async def handler():
    time.sleep(1)  # noqa because the loop is idle here
    time.sleep(2)  # NOQA\tkept
    time.sleep(3)  # noqa : EFF101
    time.sleep(4)  # noqa : F401
    time.sleep(5)  # noqanote
    time.sleep(6)  # noqa : because
";
    let p = project("noqa_note_colon", "", source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found(&json_reports(&stdout)),
        [
            (8, "EFF101", "time.sleep"),
            (9, "EFF101", "time.sleep"),
            (10, "EFF101", "time.sleep"),
        ],
        "{stdout}"
    );

    let (_, _, stderr) = p.heki(&["check", "--report-suppressed", "out.json"]);
    let doc: Value =
        serde_json::from_str(&p.read("out.json")).unwrap_or_else(|e| panic!("{e}: {stderr}"));
    let kinds: Vec<(u64, &str)> = (doc["suppressed"].as_array().unwrap().iter())
        .map(|e| {
            (
                e["line"].as_u64().unwrap(),
                e["directive"]["kind"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [(5, "noqa-bare"), (6, "noqa-bare"), (7, "noqa-code")]
    );

    let p = project(
        "noqa_note_colon_reported",
        "[tool.heki.lint]\ninline-suppressions = \"report\"\n",
        source,
    );
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    assert_eq!(
        found(&reports),
        [
            (5, "inline-suppression", "# noqa"),
            (6, "inline-suppression", "# noqa"),
            (7, "inline-suppression", "# noqa: EFF101"),
            (8, "EFF101", "time.sleep"),
            (9, "EFF101", "time.sleep"),
            (10, "EFF101", "time.sleep"),
        ],
        "{stdout}"
    );
    assert_eq!(reports[0]["column"], 20);
    // The linters' part: a bare `# noqa` speaks for them too, and `EFF101` names only a heki rule.
    let p = project(
        "noqa_note_colon_linters",
        "[tool.heki.lint.inline-suppressions]\ndeny = [\"noqa\"]\n",
        source,
    );
    let (_, stdout, _) = p.heki(&["check", "--output-format", "json"]);
    let reports = json_reports(&stdout);
    let denied: Vec<_> = (reports.iter())
        .filter(|d| d["rule_code"] == "inline-suppression")
        .map(|d| (d["line"].as_u64().unwrap(), d["message"].as_str().unwrap()))
        .collect();
    assert_eq!(
        denied,
        [
            (5, "`# noqa` suppresses linter reports inline"),
            (6, "`# noqa` suppresses linter reports inline"),
            (8, "`# noqa: F401` suppresses linter reports inline"),
        ],
        "{stdout}"
    );

    let unused = "async def handler():\n    a = 1  # noqa : EFF101, F401 kept\n    return a\n";
    let p = project("noqa_colon_unused", UNUSED, unused);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found(&json_reports(&stdout)),
        [(2, "unused-suppression", "EFF101")],
        "{stdout}"
    );
    p.heki(&["check", "--fix"]);
    assert_eq!(
        p.read("a.py"),
        "async def handler():\n    a = 1  # noqa : F401 kept\n    return a\n"
    );
}

#[test]
fn removing_a_standalone_suppression_takes_only_its_line_whatever_the_line_ending() {
    for (name, eol) in [("lf", "\n"), ("crlf", "\r\n"), ("cr", "\r")] {
        let source = format!(
            "x = 1{eol}y = 2{eol}# heki: ignore[async-blocking-call]{eol}z = 3{eol}# heki: ignore[async-blocking-call]{eol}"
        );
        let p = project(&format!("unused_fix_eol_{name}"), UNUSED, &source);
        let (code, _, stderr) = p.heki(&["check", "--fix"]);
        assert_eq!(code, 0, "{name}: {stderr}");
        assert_eq!(
            p.read("a.py"),
            format!("x = 1{eol}y = 2{eol}z = 3{eol}"),
            "{name}"
        );
    }
}

/// The shapes `tests/difftest/suppression_fix_counterexamples.py` runs on CPython, where taking a
/// comment line away with its break would change the program (a line that ends with `\` before
/// it, the first two lines): `--fix` gives each one's `fixed` text, which runs as the source does.
#[test]
fn removing_a_standalone_suppression_keeps_the_program() {
    let shapes: Vec<Value> = serde_json::from_str(
        &std::fs::read_to_string(
            common::repo_root().join("tests/difftest/suppression_fix_shapes.json"),
        )
        .unwrap(),
    )
    .unwrap();
    for (n, shape) in shapes.iter().enumerate() {
        let name = shape["name"].as_str().unwrap();
        let p = project(
            &format!("unused_fix_shape_{n}"),
            UNUSED,
            shape["source"].as_str().unwrap(),
        );
        let (code, _, stderr) = p.heki(&["check", "--fix"]);
        assert_eq!(code, 0, "{name}: {stderr}");
        assert_eq!(p.read("a.py"), shape["fixed"].as_str().unwrap(), "{name}");
    }
}

#[test]
fn several_unused_codes_of_one_comment_are_one_report() {
    let p = project(
        "unused_several",
        UNUSED,
        "async def handler():\n    return 1  # heki: ignore[EFF101, DATA101]\n",
    );
    // `DATA101` runs, so its code in the comment is judged too.
    let (code, stdout, _) = p.heki(&[
        "check",
        "--extend-select",
        "DATA101",
        "--output-format",
        "json",
    ]);
    assert_eq!(code, 1);
    let reports = json_reports(&stdout);
    assert_eq!(
        found(&reports),
        [(2, "unused-suppression", "EFF101, DATA101")]
    );
    assert_eq!(
        reports[0]["message"],
        "No `EFF101` or `DATA101` report on this line to suppress"
    );
}

#[test]
fn a_bare_heki_ignore_is_reported_when_codes_are_required_and_still_suppresses() {
    let p = project("codes_off", "", SUPPRESSED);
    let (code, stdout, _) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!((code, json_reports(&stdout).len()), (0, 0), "{stdout}");

    // Without `report-unused-suppressions`, a code that suppresses nothing (line 8) is not reported.
    let source = "import time\n\n\nasync def handler():\n    time.sleep(1)  # heki: ignore\n    x = 1  # heki: ignore\n    time.sleep(2)  # noqa\n    y = 2  # heki: ignore[EFF101]\n";
    let p = project("codes_on", CODES_REQUIRED, source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    // The `EFF101` reports stay suppressed, and a bare `# noqa` is Ruff's as much as heki's.
    assert_eq!(
        found(&reports),
        [
            (5, "suppression-without-code", "# heki: ignore"),
            (6, "suppression-without-code", "# heki: ignore"),
        ],
        "{stdout}"
    );
    assert_eq!(reports[0]["rule_slug"], "require-suppression-codes");
    assert_eq!(
        reports[0]["message"],
        "`# heki: ignore` names no rule: it suppresses every rule on this line"
    );
    assert_eq!(
        reports[0]["help"],
        "name the rules it suppresses here: `# heki: ignore[EFF101]`"
    );
    assert_eq!(
        reports[1]["help"],
        "name the rules it is for: `# heki: ignore[CODE]`"
    );
    assert!(reports.iter().all(|d| d["fix"].is_null()), "{stdout}");
    let (_, _, stderr) = p.heki(&["check", "--fix"]);
    assert!(stderr.contains("Fixed 0 issue(s)"), "{stderr}");
    assert_eq!(p.read("a.py"), source);
}

const INLINE_REPORTED: &str =
    "[tool.heki.lint]\nselect = [\"OPT121\"]\ninline-suppressions = \"report\"\n";

#[test]
fn inline_suppressions_report_each_comment_that_suppresses_a_heki_rule() {
    let source = "\
def fill(n: int) -> list[int]:
    items: list[int] = []
    for i in range(n):
        items.insert(0, i)  # heki: ignore[OPT121]
        items.insert(0, -i)  # noqa
        items.append(i)  # noqa: E501
    return items
";
    let p = project("inline_reported", INLINE_REPORTED, source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    // `# noqa: E501` silences no heki rule.
    assert_eq!(
        found(&reports),
        [
            (4, "inline-suppression", "# heki: ignore[OPT121]"),
            (5, "inline-suppression", "# noqa"),
        ],
        "{stdout}"
    );
    assert_eq!(reports[0]["rule_slug"], "inline-suppressions");
    assert_eq!(reports[0]["column"], 29);
    assert_eq!(
        reports[1]["message"],
        "`# noqa` suppresses heki rules inline"
    );
    assert_eq!(
        reports[1]["help"],
        "fix what heki reports, or ask a maintainer to allow this comment in `lint.inline-suppressions`"
    );
    assert!(reports.iter().all(|d| d["fix"].is_null()), "{stdout}");

    for config in ["", "inline-suppressions = \"allow\"\n"] {
        let lint = format!("[tool.heki.lint]\nselect = [\"OPT121\"]\n{config}");
        let p = project("inline_allowed", &lint, source);
        let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(json_reports(&stdout).is_empty(), "{config}: {stdout}");
    }
}

/// `"report"` counts a bare `# noqa` where it hides a report. An entry an older baseline has for
/// another one matches nothing: the run passes with a note, `report-unused-suppressions` and
/// `baseline-exact` fail on it, and `--update-baseline` removes it.
#[test]
fn a_baseline_entry_of_a_bare_noqa_that_hides_nothing_matches_no_report() {
    let source = "import time\n\n\nasync def handler():\n    y = 1  # noqa\n    time.sleep(1)  # noqa\n    return y\n";
    let entry = |qualname: &str| {
        format!(
            "[[entries]]\npath = \"a.py\"\nqualname = \"{qualname}\"\nrule_code = \"inline-suppression\"\ntarget = \"# noqa\"\ncount = 1\n\n"
        )
    };
    let old = format!("version = 2\n\n{}{}", entry("<module>"), entry("handler"));
    let update = ["check", "--baseline", "b.toml", "--update-baseline"];
    for (name, setting, fails) in [
        ("noqa_entry_off", "", false),
        (
            "noqa_entry_unused",
            "report-unused-suppressions = true\n",
            true,
        ),
        ("noqa_entry_exact", "baseline-exact = true\n", true),
    ] {
        let lint = format!("[tool.heki.lint]\ninline-suppressions = \"report\"\n{setting}");
        let p = project(name, &lint, source);
        p.write("b.toml", &old);
        let (code, stdout, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
        assert_eq!((code, stdout.as_str()), (i32::from(fails), ""), "{stderr}");
        let entry = "baseline entry a.py::<module> inline-suppression `# noqa`";
        assert!(stderr.contains(entry), "{stderr}");
        let (code, _, stderr) = p.heki(&update);
        assert_eq!(code, 0, "{stderr}");
        let updated = p.read("b.toml");
        assert_eq!(updated.matches("# noqa").count(), 1, "{updated}");
        assert!(updated.contains("handler"), "{updated}");
        assert_eq!(p.heki(&["check", "--baseline", "b.toml"]).0, 0);
    }
}

/// An entry for a bare `# noqa` does not say which rule's report the comment hides: a run whose
/// command line leaves out rules of the configuration keeps it, and one with them all decides it.
#[test]
fn a_run_with_fewer_rules_keeps_the_baseline_entry_of_a_bare_noqa() {
    let hiding = "import time\n\n\nasync def handler(delay):\n    time.sleep(1)  # noqa\n    time.sleep(delay)  # noqa\n";
    let old = "version = 2\n\n[[entries]]\npath = \"a.py\"\nqualname = \"handler\"\nrule_code = \"inline-suppression\"\ntarget = \"# noqa\"\ncount = 2\n";
    let config = "[tool.heki.lint]\ninline-suppressions = \"report\"\nheuristic = true\n";
    let p = project("noqa_entry_narrowed", config, hiding);
    let check = ["check", "--baseline", "b.toml"];
    let update = [&check[..], &["--update-baseline"]].concat();
    assert_eq!(p.heki(&update).0, 0);
    let recorded = p.read("b.toml");
    assert!(recorded.contains("count = 2"), "{recorded}");
    let narrowings: [&[&str]; 4] = [
        &["--select", "OPT101"],
        &["--ignore", "EFF101"],
        &["--ignore", "OPT101", "--select", "EFF"],
        &["--no-heuristic"],
    ];
    for narrowing in narrowings {
        p.write("b.toml", &recorded);
        let (code, _, stderr) = p.heki(&[&update[..], narrowing].concat());
        assert_eq!(code, 0, "{narrowing:?}: {stderr}");
        assert_eq!(p.read("b.toml"), recorded, "{narrowing:?}");
        assert_eq!(p.heki(&check).0, 0, "{narrowing:?}");

        p.write("b.toml", old);
        let upgrade = ["baseline", "upgrade", "--baseline", "b.toml"];
        let (code, _, stderr) = p.heki(&[&upgrade[..], narrowing].concat());
        assert_eq!(code, 2, "{narrowing:?}: {stderr}");
        assert!(
            stderr.contains("has 1 entry(ies) of rules this run leaves out: a.py::handler inline-suppression `# noqa`"),
            "{narrowing:?}: {stderr}"
        );
        assert_eq!(p.read("b.toml"), old, "{narrowing:?}");
    }
    // The rules of the configuration, and more: the run decides the entry.
    p.write("a.py", &hiding.replace("sleep(1)", "sleep"));
    for widening in [
        &[][..],
        &["--extend-select", "OPT121"],
        &["--select", "ALL"],
    ] {
        p.write("b.toml", &recorded);
        let (code, _, stderr) = p.heki(&[&update[..], widening].concat());
        assert_eq!(code, 0, "{widening:?}: {stderr}");
        let updated = p.read("b.toml");
        assert!(
            updated.contains("# noqa") && !updated.contains("count = 2"),
            "{widening:?}: {updated}"
        );
    }
}

#[test]
fn inline_suppressions_are_read_as_the_suppressions_read_them_and_still_suppress() {
    let source = "\
def fill(n: int) -> list[int]:
    items: list[int] = []
    for i in range(n):
        items.insert(0, i)  # heki: ignore[list-front-insert]
        items.insert(0, -i)  # noqa: E501, OPT121
        items.insert(0, 2 * i)  # noqa: E501 see OPT121
        items.insert(0, 3 * i)  # heki: ignore[OPT121]  # noqa
        items.insert(0, 4 * i)  # type: ignore  # NOQA: list-front-insert
        items.append(i)  # noqa: E501
    return items  # heki: ignore
";
    let p = project("inline_forms", INLINE_REPORTED, source);
    let (code, stdout, stderr) = p.heki(&["check", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports = json_reports(&stdout);
    // The `OPT121` reports the comments name stay hidden. A rule named in the note after a
    // `noqa` list suppresses nothing (line 6), and each directive of a comment is a report of
    // its own (line 7).
    assert_eq!(
        found(&reports),
        [
            (4, "inline-suppression", "# heki: ignore[list-front-insert]"),
            (5, "inline-suppression", "# noqa: E501, OPT121"),
            (6, "OPT121", "items"),
            (7, "inline-suppression", "# heki: ignore[OPT121]"),
            (7, "inline-suppression", "# noqa"),
            (8, "inline-suppression", "# noqa: list-front-insert"),
            (10, "inline-suppression", "# heki: ignore"),
        ],
        "{stdout}"
    );
    assert_eq!(reports[4]["column"], 57);
    assert_eq!(reports[5]["column"], 49);
}

#[test]
fn baseline_entries_that_matched_nothing_fail_the_run_when_asked() {
    let entry = |path: &str, code: &str, target: &str| {
        format!(
            "[[entries]]\npath = \"{path}\"\nqualname = \"handler\"\nrule_code = \"{code}\"\ntarget = \"{target}\"\ncount = 1\n\n"
        )
    };
    let baseline = format!(
        "version = 2\n\n{}{}{}",
        entry("a.py", "EFF101", "time.sleep"),
        entry("b.py", "EFF101", "time.sleep"),
        entry("a.py", "EFF117", "Shared.items"),
    );
    let clean = "async def handler():\n    return 1\n";
    for (name, config, unused) in [
        ("entries_off", "", false),
        ("entries_on", UNUSED, true),
        ("entries_exact", EXACT, true),
    ] {
        let p = project(name, config, clean);
        p.write("b.py", clean);
        p.write("heki-baseline.toml", &baseline);
        let (code, _, stderr) = p.heki(&["check", "--baseline", "heki-baseline.toml", "a.py"]);
        // `b.py` was not checked, and `EFF117` (heuristic, left off) did not run.
        let reported = "error: baseline entry a.py::handler EFF101 `time.sleep` matched no report (`--update-baseline` removes it)";
        assert_eq!(stderr.contains(reported), unused, "{stderr}");
        assert_eq!(code, i32::from(unused), "{stderr}");
        assert!(
            !stderr.contains("b.py::handler EFF101 `time.sleep` matched"),
            "{stderr}"
        );
        assert!(
            !stderr.contains("EFF117 `Shared.items` matched"),
            "{stderr}"
        );
        assert_eq!(
            stderr.contains("a.py::handler EFF101 `time.sleep` can shrink 1 -> 0"),
            !unused,
            "{stderr}"
        );
        // An entry of a rule that did not run is not judged.
        assert!(
            stderr.contains(
                "note: baseline entry a.py::handler EFF117 `Shared.items` can shrink 1 -> 0"
            ),
            "{stderr}"
        );
    }
}

#[test]
fn an_exact_baseline_fails_on_an_entry_that_can_shrink() {
    let two = "import time\n\n\nasync def handler():\n    time.sleep(1)\n    time.sleep(2)\n";
    for (name, config, fails) in [("exact_off", "", false), ("exact_on", EXACT, true)] {
        let p = project(name, config, two);
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
        assert_eq!(code, 0, "{stderr}");
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(!stderr.contains("can shrink"), "{stderr}");
        p.write("a.py", &two.replace("    time.sleep(2)\n", ""));
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
        let level = if fails { "error" } else { "note" };
        assert!(
            stderr.contains(&format!("{level}: baseline entry a.py::handler EFF101 `time.sleep` can shrink 2 -> 1 (`--update-baseline`)")),
            "{stderr}"
        );
        assert_eq!(code, i32::from(fails), "{stderr}");
        // A `--touched` run judges the entries in view only.
        p.write("b.py", "x = 1\n");
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--touched", "b.py"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(!stderr.contains("can shrink"), "{stderr}");
    }
}

#[test]
fn a_baseline_entry_of_a_withheld_heuristic_report_still_matches() {
    // `EFF102` reports a request in a loop, and its report here is heuristic (the request runs
    // only when `flag` holds): recorded with `--heuristic`, it is withheld without it.
    let sometimes = "import requests\n\n\ndef fetch_all(urls, flag):\n    for u in urls:\n        if flag:\n            requests.get(u, timeout=5)\n";
    for (name, config) in [
        ("entries_withheld", UNUSED),
        ("entries_withheld_exact", EXACT),
    ] {
        withheld_report_matches_its_entry(&project(name, config, sometimes));
    }
}

fn withheld_report_matches_its_entry(p: &Project) {
    let (code, _, stderr) = p.heki(&[
        "check",
        "--heuristic",
        "--baseline",
        "b.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{stderr}");
    assert!(p.read("b.toml").contains("rule_code = \"EFF102\""));
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
    // The run does not count a report it withholds that the baseline allows.
    assert!(!stderr.contains("Not shown:"), "{stderr}");
    assert!(!stderr.contains("matched no report"), "{stderr}");
    p.write(
        "a.py",
        "def fetch_all(urls, flag):\n    return list(urls)\n",
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("EFF102 `requests.get` matched no report"),
        "{stderr}"
    );
}

#[test]
fn github_actions_get_annotations_unless_a_format_is_chosen() {
    let p = project(
        "github_actions",
        "",
        "import time\n\n\nasync def handler():\n    time.sleep(1)\n",
    );
    let run = |env: &[(&str, &str)], args: &[&str]| {
        let out = common::heki_command()
            .arg("check")
            .args(args)
            .envs(env.iter().copied())
            .current_dir(&p.dir)
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let github = run(&[("GITHUB_ACTIONS", "true")], &[]);
    assert!(github.starts_with("::error "), "{github}");
    for (env, args, start) in [
        (
            &[("GITHUB_ACTIONS", "false")][..],
            &[][..],
            "a.py:5:5: EFF101 ",
        ),
        (
            &[("GITHUB_ACTIONS", "true")],
            &["--output-format", "concise"],
            "a.py:5:5: EFF101 ",
        ),
        (
            &[("GITHUB_ACTIONS", "true"), ("HEKI_OUTPUT_FORMAT", "full")],
            &[],
            "a.py:5:5: EFF101 ",
        ),
        (&[("HEKI_OUTPUT_FORMAT", "github")], &[], "::error "),
        (
            &[("HEKI_OUTPUT_FORMAT", "github")],
            &["--output-format", "concise"],
            "a.py:5:5: EFF101 ",
        ),
    ] {
        let out = run(env, args);
        assert!(out.starts_with(start), "{env:?} {args:?}: {out}");
    }
}

#[test]
fn the_server_reports_unused_codes_and_removes_them() {
    let p = project("unused_lsp", UNUSED, SUPPRESSED);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&a, SUPPRESSED);
    let diags = lsp.diagnostics(&a, |d| d.len() == 4);
    assert!(
        codes(&diags).iter().all(|c| c == "unused-suppression"),
        "{diags:#?}"
    );
    // Line 7: `    b = 2  # noqa: F401, EFF101`.
    let actions = lsp.code_actions(&a, &diags[1]["range"], &diags[1..2]);
    assert_eq!(actions.len(), 1, "{actions:#?}");
    assert_eq!(actions[0]["title"], "Remove `EFF101` from the suppression");
    assert_eq!(actions[0]["kind"], "quickfix");
    assert_eq!(actions[0]["isPreferred"], true);
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0],
        json!({
            "range": {"start": {"line": 6, "character": 19}, "end": {"line": 6, "character": 31}},
            "newText": "F401"
        })
    );
    let actions = lsp.code_actions(&a, &diags[2]["range"], &diags[2..3]);
    assert_eq!(actions[0]["title"], "Remove the suppression");
    lsp.stop(true);
}

/// The server's quick fix is the same edit: the note after the list stays.
#[test]
fn the_server_keeps_the_note_after_a_noqa_list() {
    let source = "async def handler():\n    a = 1  # noqa: F401, EFF101 kept for side effects\n    return a\n";
    let p = project("unused_lsp_note", UNUSED, source);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&a, source);
    let diags = lsp.diagnostics(&a, |d| d.len() == 1);
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags[0..1]);
    assert_eq!(actions[0]["title"], "Remove `EFF101` from the suppression");
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0],
        json!({
            "range": {"start": {"line": 1, "character": 19}, "end": {"line": 1, "character": 31}},
            "newText": "F401"
        })
    );
    lsp.stop(true);
}

/// The server's quick fix is the same edit: after a line that ends with `\`, the comment line
/// keeps its break, so `+ 2` stays a statement of its own.
#[test]
fn the_server_removes_a_comment_line_after_a_continued_line_keeping_its_break() {
    let source = "x = 1 \\\n# heki: ignore[EFF101]\n+ 2\nprint(x)\n";
    let p = project("unused_lsp_continued", UNUSED, source);
    let a = uri(&p.dir.join("a.py"));
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&a, source);
    let diags = lsp.diagnostics(&a, |d| d.len() == 1);
    let actions = lsp.code_actions(&a, &diags[0]["range"], &diags[0..1]);
    assert_eq!(actions[0]["title"], "Remove the suppression");
    assert_eq!(actions[0]["isPreferred"], true);
    assert_eq!(
        actions[0]["edit"]["changes"][&a][0],
        json!({
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 22}},
            "newText": ""
        })
    );
    lsp.stop(true);
}

#[test]
fn baseline_entries_of_reports_on_comments_are_judged_by_their_settings() {
    let both =
        "[tool.heki.lint]\nreport-unused-suppressions = true\nrequire-suppression-codes = true\n";
    let p = project(
        "entries_of_comments",
        both,
        "def f():\n    x = 1  # heki: ignore\n    y = 2  # heki: ignore[EFF101]\n    return x + y\n",
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    for code in ["unused-suppression", "suppression-without-code"] {
        assert!(
            recorded.contains(&format!("rule_code = \"{code}\"")),
            "{recorded}"
        );
    }
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
    p.write("a.py", "def f():\n    return 3\n");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    for entry in [
        "a.py::f suppression-without-code `# heki: ignore` matched no report",
        "a.py::f unused-suppression `EFF101` matched no report",
    ] {
        assert!(stderr.contains(entry), "{stderr}");
    }
}

/// A baseline records an inline suppression as it records the other reports on comments, so
/// only a new one fails the run.
#[test]
fn a_baseline_records_inline_suppressions_and_a_new_one_fails_the_run() {
    let lint =
        "[tool.heki.lint]\ninline-suppressions = \"report\"\nreport-unused-suppressions = true\n";
    let p = project(
        "inline_baseline",
        lint,
        "import time\n\n\nasync def f():\n    time.sleep(1)  # noqa: EFF101\n",
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    assert!(
        recorded.contains(
            "{ rule_code = \"inline-suppression\", path = \"a.py\", qualname = \"f\", target = \"# noqa: EFF101\" }"
        ),
        "{recorded}"
    );
    assert!(!recorded.contains("\"EFF101\""), "{recorded}");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");

    p.write(
        "a.py",
        "import time\n\n\nasync def f():\n    time.sleep(1)  # noqa: EFF101\n    time.sleep(2)  # heki: ignore\n",
    );
    let (code, stdout, stderr) =
        p.heki(&["check", "--baseline", "b.toml", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(
        found(&json_reports(&stdout)),
        [(6, "inline-suppression", "# heki: ignore")],
        "{stdout}"
    );

    // Without the comment, its entry matches nothing.
    p.write("a.py", "async def f():\n    return 1\n");
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("a.py::f inline-suppression `# noqa: EFF101` matched no report"),
        "{stderr}"
    );
}

/// The page of the lint settings, which lists each setting that asks for a report on a
/// suppression comment.
const LINT_SETTINGS: &str = "https://heki.koxudaxi.dev/configuration/#rule-selection-toolhekilint";

/// What the full text output of `heki check` ends with: where each report is explained.
fn footer(name: &str, config: &str, source: &str) -> String {
    let p = project(name, config, source);
    let (_, _, stderr) = p.heki(&["check", "--output-format", "full"]);
    stderr
}

/// A report of no rule has no `heki rule` page: the footer points it to the section that lists
/// the setting asking for it.
#[test]
fn the_footer_points_an_unused_suppression_to_its_setting() {
    let stderr = footer("footer_unused", UNUSED, SUPPRESSED);
    let line = format!("unused-suppression  report-unused-suppressions  {LINT_SETTINGS}\n");
    assert!(stderr.ends_with(&line), "{stderr}");
    assert!(!stderr.contains("heki rule unused-suppression"), "{stderr}");
}

#[test]
fn the_footer_points_an_inline_suppression_to_its_setting_and_a_rule_to_its_page() {
    let config = "[tool.heki.lint]\ninline-suppressions = \"report\"\n";
    let source =
        "import time\n\n\nasync def f():\n    time.sleep(1)\n    time.sleep(2)  # noqa: EFF101\n";
    let stderr = footer("footer_inline", config, source);
    let lines = format!(
        "EFF101              async-blocking-call  heki rule EFF101  https://heki.koxudaxi.dev/rules/async-blocking-call/\n\
         inline-suppression  inline-suppressions                    {LINT_SETTINGS}\n"
    );
    assert!(stderr.ends_with(&lines), "{stderr}");
    assert!(!stderr.contains("heki rule inline-suppression"), "{stderr}");

    let p = project("footer_sarif", config, source);
    let (_, sarif, _) = p.heki(&["check", "--output-format", "sarif"]);
    let sarif: Value = serde_json::from_str(&sarif).unwrap();
    let rules = sarif["runs"][0]["tool"]["driver"]["rules"]
        .as_array()
        .unwrap();
    let inline = rules.iter().find(|r| r["id"] == "inline-suppression");
    assert_eq!(inline.unwrap()["helpUri"], LINT_SETTINGS, "{sarif}");
}

/// The server offers `# heki: ignore[CODE]` for a diagnostic only where the comment it writes
/// cannot be a report itself: heki's comments are not denied, or an allow table without `scopes`
/// allows them with that code.
#[test]
fn the_server_offers_no_ignore_comment_when_inline_suppressions_are_reported() {
    let table = "[tool.heki.lint.inline-suppressions]\n";
    let allow = "\n[[tool.heki.lint.inline-suppressions.allow]]\ntools = [\"heki\"]\n";
    for (config, offered) in [
        ("".to_owned(), true),
        (
            "[tool.heki.lint]\ninline-suppressions = \"allow\"\n".to_owned(),
            true,
        ),
        (
            "[tool.heki.lint]\ninline-suppressions = \"report\"\n".to_owned(),
            false,
        ),
        (
            format!("{table}deny = [\"linters\", \"type-ignore\"]\n"),
            true,
        ),
        (table.to_owned(), false),
        (format!("{table}{allow}"), true),
        (
            format!("{table}{allow}codes = [\"async-blocking-call\"]\n"),
            true,
        ),
        (format!("{table}{allow}codes = [\"EFF102\"]\n"), false),
        (format!("{table}{allow}scopes = [\"a\"]\n"), false),
    ] {
        let p = project("ignore_action", &config, BLOCKING);
        let a = uri(&p.dir.join("a.py"));
        let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
        lsp.request(
            "initialize",
            json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
        );
        lsp.notify("initialized", json!({}));
        lsp.ready();
        lsp.open(&a, BLOCKING);
        let diags = lsp.diagnostics(&a, |d| d.len() == 3);
        let actions = lsp.code_actions(&a, &diags[0]["range"], &diags[0..1]);
        let titles: Vec<&str> = actions
            .iter()
            .map(|a| a["title"].as_str().unwrap())
            .collect();
        let expected: &[&str] = if offered {
            &["Suppress EFF101 with `# heki: ignore[EFF101]`"]
        } else {
            &[]
        };
        assert_eq!(titles, expected, "{config}");
        lsp.stop(true);
    }
}

/// Two blocking calls in `handler` and one in `other` (`EFF101`).
const BLOCKING: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n    time.sleep(2)\n\n\nasync def other():\n    time.sleep(1)\n";

const HEADER: &str =
    "# heki Ratchet baseline: counts may only shrink (`heki check --update-baseline`).\n";

/// A baseline entry of `EFF101` at `time.sleep` in `qualname`, in `group` unless it is empty.
fn sleep_entry(qualname: &str, count: u32, group: &str) -> String {
    let group = if group.is_empty() {
        String::new()
    } else {
        format!("group = \"{group}\"\n")
    };
    format!(
        "\n[[entries]]\npath = \"a.py\"\nqualname = \"{qualname}\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = {count}\n{group}"
    )
}

/// A `[[groups]]` table.
fn baseline_group(name: &str) -> String {
    format!("\n[[groups]]\nname = \"{name}\"\nreason = \"Predates the rule; shrink only.\"\n")
}

/// `--update-baseline` keeps the group of each entry it keeps, drops a group without entries,
/// and writes version 4 only while a group is left.
#[test]
fn baseline_entries_keep_their_groups_through_an_update() {
    let p = project("baseline_groups", "", BLOCKING);
    let update = ["check", "--baseline", "b.toml", "--update-baseline"];
    let (code, _, stderr) = p.heki(&update);
    assert_eq!(code, 0, "{stderr}");
    let recorded = p.read("b.toml");
    let inline = format!(
        "{HEADER}{WRITTEN}\nentries = [\n  {{ rule_code = \"EFF101\", path = \"a.py\", qualname = \"handler\", target = \"time.sleep\", count = 2 }},\n  {{ rule_code = \"EFF101\", path = \"a.py\", qualname = \"other\", target = \"time.sleep\" }},\n]\n"
    );
    assert_eq!(recorded, inline);
    // A version 6 file is read and written as it is.
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(p.read("b.toml"), inline);
    // So is a version 3 file, with every key of every entry.
    let plain = format!(
        "{HEADER}version = 3\n{}{}",
        sleep_entry("handler", 2, ""),
        sleep_entry("other", 1, "")
    );
    p.write("b.toml", &plain);
    assert_eq!(p.heki(&["check", "--baseline", "b.toml"]).0, 0);
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(p.read("b.toml"), plain);
    // A rise is one new line in a version 5 file, and a fall changes one line.
    p.write("b.toml", &inline);
    p.write("a.py", &BLOCKING.replace("    time.sleep(2)\n", ""));
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(p.read("b.toml"), inline.replace(", count = 2 }", " }"));
    p.write("a.py", BLOCKING);
    assert_eq!(p.heki(&["check", "--baseline", "b.toml"]).0, 1);
    // A version 5 file with groups keeps its inline form, as version 6.
    p.write(
        "b.toml",
        "version = 5\ngroups = [\n  { name = \"legacy\", reason = \"Predates the \\\"rule\\\" in a\\\\b.\" },\n]\nentries = [\n  { rule_code = \"EFF101\", path = \"a.py\", qualname = \"handler\", target = \"time.sleep\", count = 2, group = \"legacy\" },\n  { rule_code = \"EFF101\", path = \"a.py\", qualname = \"other\", target = \"time.sleep\" },\n]\n",
    );
    let grouped_inline = format!(
        "{HEADER}{}",
        p.read("b.toml").replace("version = 5", WRITTEN)
    );
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(p.read("b.toml"), grouped_inline);
    // Only version 5 leaves a `count` out.
    p.write("b.toml", &plain.replace("count = 2\n", ""));
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("without a `count`"), "{stderr}");
    p.write("a.py", BLOCKING);
    p.write("b.toml", &plain);

    let grouped = |handler: u32| {
        format!(
            "{HEADER}version = 4\n{}{}{}",
            baseline_group("legacy"),
            sleep_entry("handler", handler, "legacy"),
            sleep_entry("other", 1, "")
        )
    };
    p.write(
        "b.toml",
        &format!(
            "version = 4\n{}{}{}{}",
            baseline_group("spare"),
            baseline_group("legacy"),
            sleep_entry("handler", 2, "legacy"),
            sleep_entry("other", 1, "")
        ),
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
    // The group with no entry is dropped.
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(p.read("b.toml"), grouped(2));
    // An entry that shrinks stays in its group.
    p.write("a.py", &BLOCKING.replace("    time.sleep(2)\n", ""));
    let (code, _, stderr) = p.heki(&update);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("b.toml"), grouped(1));
    // A new report is no regression only in a new baseline, so no update puts one in a group:
    // one that grew leaves the file as it is.
    p.write("a.py", BLOCKING);
    let (code, _, stderr) = p.heki(&update);
    assert_eq!(code, 1, "{stderr}");
    assert_eq!(p.read("b.toml"), grouped(1));
    // An emptied group goes with its last entry, and the file is version 3 again.
    p.write(
        "a.py",
        "import time\n\n\nasync def other():\n    time.sleep(1)\n",
    );
    assert_eq!(p.heki(&update).0, 0);
    assert_eq!(
        p.read("b.toml"),
        format!("{HEADER}version = 3\n{}", sleep_entry("other", 1, ""))
    );
}

/// `lint.baseline-reasons = "required"`: an entry in no group fails the run.
#[test]
fn required_baseline_reasons_fail_on_an_entry_in_no_group() {
    for (name, reasons, fails) in [
        ("baseline_reasons_optional", "optional", false),
        ("baseline_reasons_required", "required", true),
    ] {
        let config = format!("[tool.heki.lint]\nbaseline-reasons = \"{reasons}\"\n");
        let p = project(name, &config, BLOCKING);
        // An update records the reports; the groups are the user's to give.
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
        assert_eq!(code, 0, "{stderr}");
        let error = |qualname: &str| {
            format!(
                "error: baseline entry a.py::{qualname} EFF101 `time.sleep` is in no group (`lint.baseline-reasons = \"required\"`)"
            )
        };
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
        assert_eq!(code, i32::from(fails), "{stderr}");
        for qualname in ["handler", "other"] {
            assert_eq!(stderr.contains(&error(qualname)), fails, "{stderr}");
        }
        p.write(
            "b.toml",
            &format!(
                "version = 4\n{}{}{}",
                baseline_group("legacy"),
                sleep_entry("handler", 2, "legacy"),
                sleep_entry("other", 1, "")
            ),
        );
        // A run over part of the project judges every entry: the groups are the file's.
        p.write("b.py", "x = 1\n");
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "b.py"]);
        assert_eq!(code, i32::from(fails), "{stderr}");
        assert!(!stderr.contains(&error("handler")), "{stderr}");
        assert_eq!(stderr.contains(&error("other")), fails, "{stderr}");
        p.write(
            "b.toml",
            &p.read("b.toml")
                .replace("count = 1\n", "count = 1\ngroup = \"legacy\"\n"),
        );
        let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
        assert_eq!(code, 0, "{stderr}");
    }
}

/// `lint.baseline-exact` judges an entry in a group as any other, and the update that shrinks it
/// keeps its group.
#[test]
fn an_exact_baseline_judges_grouped_entries() {
    let p = project("baseline_groups_exact", EXACT, BLOCKING);
    let grouped = |handler: u32| {
        format!(
            "{HEADER}version = 4\n{}{}{}",
            baseline_group("legacy"),
            sleep_entry("handler", handler, "legacy"),
            sleep_entry("other", 1, "legacy")
        )
    };
    p.write("b.toml", &grouped(2));
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
    p.write("a.py", &BLOCKING.replace("    time.sleep(2)\n", ""));
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains("error: baseline entry a.py::handler EFF101 `time.sleep` can shrink 2 -> 1 (`--update-baseline`)"),
        "{stderr}"
    );
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(p.read("b.toml"), grouped(1));
    let (code, _, stderr) = p.heki(&["check", "--baseline", "b.toml"]);
    assert_eq!(code, 0, "{stderr}");
}

/// The first lines of a baseline this heki writes from scratch.
const WRITTEN: &str = concat!(
    "version = 8\nwritten-by = \"",
    env!("CARGO_PKG_VERSION"),
    "\""
);
