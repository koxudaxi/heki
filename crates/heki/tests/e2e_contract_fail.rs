//! `fail = true` on a contract table: its reports fail `heki check` whatever their tier and
//! severity, and nothing else changes but the level of their GitHub annotations, which says
//! whether a report fails the run (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

const APP: &str = r#"class Model:
    def __init__(self) -> None:
        self.value = 0

    def touch(self) -> None:
        pass


class Store:
    def update(self, m: Model) -> None:
        m.value = 1
        m.touch()
        print(m.value)


def outside(m: Model) -> None:
    m.value = 2
    m.touch()
    print(m.value)
"#;

const TREE: &str = r#"class Node:
    def __init__(self) -> None:
        self.kids: list[int] = []


class Index:
    def refresh(self) -> None:
        pass


def careless(node: Node, kid: int) -> None:
    node.kids.append(kid)
"#;

const SHARED: &str = r#"def load() -> dict[str, int]:
    return {}


def bad() -> None:
    d = load()
    d["x"] = 1
"#;

const RENDER: &str = r#"class Model:
    def __init__(self) -> None:
        self.value = 0


def render(m: Model) -> None:
    m.value = 1
"#;

/// One contract kind with a violation: its table without the `fail` line, the files, and the
/// rule that reports.
struct Kind {
    key: &'static str,
    table: &'static str,
    files: &'static [(&'static str, &'static str)],
    rule: &'static str,
}

impl Kind {
    /// The tier of its report: an import of a project module is established, and no other kind of
    /// contract has an exact tier.
    fn tier(&self) -> &'static str {
        match self.rule {
            "IMP201" => "exact",
            _ => "heuristic",
        }
    }
}

const KINDS: &[Kind] = &[
    Kind {
        key: "write-owners",
        table: "name = \"o\"\ntargets = [\"Model.value\"]\nallowed-writers = [\"app.Store.*\"]\n",
        files: &[("app.py", APP)],
        rule: "MUT201",
    },
    Kind {
        key: "read-owners",
        table: "name = \"o\"\ntargets = [\"Model.value\"]\nallowed-readers = [\"app.Store.*\"]\n",
        files: &[("app.py", APP)],
        rule: "MUT203",
    },
    Kind {
        key: "call-owners",
        table: "name = \"o\"\ntargets = [\"Model.touch\"]\nallowed-callers = [\"app.Store.*\"]\n",
        files: &[("app.py", APP)],
        rule: "MUT204",
    },
    Kind {
        key: "effect-boundaries",
        table: "name = \"o\"\nscopes = [\"app.render\"]\nforbid-writes = [\"Model.value\"]\n",
        files: &[("app.py", RENDER)],
        rule: "EFF201",
    },
    Kind {
        key: "invalidation",
        table: "name = \"o\"\ntargets = [\"Node.kids\"]\ninvalidators = [\"Index.refresh\"]\n",
        files: &[("app.py", TREE)],
        rule: "MUT208",
    },
    Kind {
        key: "readonly-returns",
        table: "name = \"o\"\nproducers = [\"app.load\"]\n",
        files: &[("app.py", SHARED)],
        rule: "MUT202",
    },
    Kind {
        key: "import-boundaries",
        table: "name = \"o\"\nimporters = [\"pkg.a\"]\nforbid-imports = [\"pkg.b\"]\n",
        files: &[
            ("pkg/__init__.py", ""),
            ("pkg/a.py", "import pkg.b\n"),
            ("pkg/b.py", ""),
        ],
        rule: "IMP201",
    },
];

/// The project of `kind` with `fail` as a line of its table (`""` for none).
fn project(name: &str, kind: &Kind, fail: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\nrequires-python = \">=3.11\"\n\n[[tool.heki.{}]]\n{}{fail}",
            kind.key, kind.table
        ),
    );
    for (path, text) in kind.files {
        p.write(path, text);
    }
    p
}

/// `heki check` as CI runs it: no `--fail-on`, no `--heuristic`.
fn check(p: &Project, args: &[&str]) -> (i32, String, String) {
    let mut all = vec!["check"];
    all.extend_from_slice(args);
    p.heki(&all)
}

fn reports(stdout: &str) -> Vec<Value> {
    serde_json::from_str(stdout).unwrap_or_else(|e| panic!("{e}: {stdout}"))
}

#[test]
fn a_table_fails_the_run_unless_it_says_fail_false() {
    for kind in KINDS {
        let key = kind.key;
        for (fail, expected) in [("", 1), ("fail = false\n", 0), ("fail = true\n", 1)] {
            let p = project("fail_kind", kind, fail);
            let (code, out, err) = check(&p, &["--output-format", "json"]);
            assert_eq!(code, expected, "{key} {fail:?}: {out}{err}");
            let found = reports(&out);
            assert!(
                found.iter().any(|d| d["rule_code"] == kind.rule),
                "{key}: {out}"
            );
        }
        // `fail = false` is today's behaviour: `fail-on` still decides.
        let p = project("fail_kind_off", kind, "fail = false\n");
        let (code, out, err) = check(&p, &["--fail-on", "warning"]);
        assert_eq!(code, 1, "{key}: {out}{err}");
    }
}

/// The project of `kind` whose `<kind>-defaults` table sets `fail = true`, and whose table
/// carries `own` (a `fail` line or none).
fn project_with_defaults(name: &str, kind: &Kind, own: &str) -> Project {
    let p = project(name, kind, own);
    let config = p.read("pyproject.toml");
    p.write(
        "pyproject.toml",
        &format!("{config}\n[tool.heki.{}-defaults]\nfail = true\n", kind.key),
    );
    p
}

#[test]
fn fail_in_a_defaults_table_applies_to_its_tables_and_their_own_fail_wins() {
    for kind in KINDS {
        let key = kind.key;
        for (own, expected) in [("", 1), ("fail = true\n", 1), ("fail = false\n", 0)] {
            let p = project_with_defaults("fail_defaults", kind, own);
            let (code, out, err) = check(&p, &["--output-format", "json"]);
            assert_eq!(code, expected, "{key} {own:?}: {out}{err}");
            assert!(
                reports(&out).iter().any(|d| d["rule_code"] == kind.rule),
                "{key}: {out}"
            );
        }
    }
}

/// The severity of each report of `out` in `format`, set to null in the returned output.
fn without_severities(format: &str, out: &str) -> (Vec<Value>, Value) {
    let mut out: Value = serde_json::from_str(out).unwrap_or_else(|e| panic!("{e}: {out}"));
    let (list, field) = match format {
        "json" => (&mut out, "severity"),
        _ => (&mut out["runs"][0]["results"], "level"),
    };
    let severities = (list.as_array_mut().unwrap().iter_mut())
        .map(|d| d[field].take())
        .collect();
    (severities, out)
}

/// `fail = true` makes each report of the contract an `error` and changes nothing else in the
/// output. Without it a report of a contract, exact or heuristic, is a `warning`.
#[test]
fn fail_true_changes_only_the_severity_of_the_reports() {
    for kind in KINDS {
        for format in ["json", "sarif", "concise"] {
            let without = project("fail_same", kind, "fail = false\n");
            let with = project("fail_same", kind, "fail = true\n");
            let (_, plain, _) = check(&without, &["--output-format", format]);
            let (_, failing, _) = check(&with, &["--output-format", format]);
            assert!(!plain.is_empty(), "{} {format}", kind.key);
            if format == "concise" {
                // The label is the report's final severity: only that differs.
                let label = |severity: &str| match kind.tier() {
                    "exact" => format!("[{severity}]"),
                    tier => format!("[{severity}, {tier}]"),
                };
                assert!(plain.contains(&label("warning")), "{} {plain}", kind.key);
                assert_eq!(
                    plain.replace(&label("warning"), &label("error")),
                    failing,
                    "{} {format}",
                    kind.key
                );
                continue;
            }
            let (plain_severities, plain) = without_severities(format, &plain);
            let (failing_severities, failing) = without_severities(format, &failing);
            assert_eq!(plain, failing, "{} {format}", kind.key);
            assert!(!plain_severities.is_empty(), "{} {format}", kind.key);
            assert!(
                plain_severities.iter().all(|s| s == "warning"),
                "{} {format}: {plain_severities:?}",
                kind.key
            );
            assert!(
                failing_severities.iter().all(|s| s == "error"),
                "{} {format}: {failing_severities:?}",
                kind.key
            );
        }
        let with = project("fail_tier", kind, "fail = true\n");
        let (_, out, _) = check(&with, &["--output-format", "json"]);
        for d in reports(&out) {
            assert_eq!(d["certainty"], kind.tier(), "{} {d:#}", kind.key);
        }
    }
}

/// A GitHub annotation has the severity of its report: a report of a contract is a warning, and
/// with `fail = true` an error. Nothing else in the line changes.
#[test]
fn a_github_annotation_of_a_failing_contract_is_an_error() {
    let level_and_rest = |line: &str| -> (String, String) {
        let (level, rest) = line.strip_prefix("::").unwrap().split_once(' ').unwrap();
        (level.to_owned(), rest.to_owned())
    };
    for kind in KINDS {
        let key = kind.key;
        let without = project("fail_github", kind, "fail = false\n");
        let with = project("fail_github", kind, "fail = true\n");
        let (_, plain, _) = check(&without, &["--output-format", "github"]);
        let (_, failing, _) = check(&with, &["--output-format", "github"]);
        let (_, json, _) = check(&with, &["--output-format", "json"]);
        let severities: Vec<Value> = reports(&json)
            .iter()
            .map(|d| d["severity"].clone())
            .collect();
        assert!(!severities.is_empty(), "{key}");
        assert_eq!(plain.lines().count(), severities.len(), "{key}: {plain}");
        assert_eq!(
            failing.lines().count(),
            severities.len(),
            "{key}: {failing}"
        );
        for ((plain, failing), severity) in plain.lines().zip(failing.lines()).zip(severities) {
            let (plain_level, plain_rest) = level_and_rest(plain);
            let (failing_level, failing_rest) = level_and_rest(failing);
            assert_eq!(plain_rest, failing_rest, "{key}");
            assert_eq!(plain_level, "warning", "{key}: {plain}");
            assert_eq!(failing_level, "error", "{key}: {failing}");
            assert_eq!(
                failing_level,
                severity.as_str().unwrap(),
                "{key}: {failing}"
            );
        }
    }
}

const TWO_TABLES: &str = r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "gate"
targets = ["Model.value"]
allowed-writers = ["app.Store.*"]
fail = true

[[tool.heki.write-owners]]
name = "advice"
targets = ["Model.other"]
allowed-writers = ["app.Store.*"]
fail = false
"#;

const TWO_TABLES_APP: &str = r#"class Model:
    def __init__(self) -> None:
        self.value = 0
        self.other = 0


def writes_advice(m: Model) -> None:
    m.other = 1
"#;

#[test]
fn only_the_tables_with_fail_true_fail_the_run() {
    let p = Project::new("fail_two_tables");
    p.write("pyproject.toml", TWO_TABLES)
        .write("app.py", TWO_TABLES_APP);
    // The other table's report is a heuristic warning, and does not fail the run.
    let (code, out, err) = check(&p, &["--output-format", "json"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(reports(&out).len(), 1, "{out}");
    p.write(
        "app.py",
        &format!("{TWO_TABLES_APP}\n\ndef writes_gate(m: Model) -> None:\n    m.value = 1\n"),
    );
    let (code, out, err) = check(&p, &["--output-format", "json"]);
    assert_eq!(code, 1, "{out}{err}");
    assert_eq!(reports(&out).len(), 2, "{out}");
}

#[test]
fn a_report_the_baseline_records_does_not_fail_and_a_new_one_does() {
    let kind = &KINDS[0];
    let p = project("fail_baseline", kind, "fail = true\n");
    let (code, _, err) = check(&p, &["--baseline", "base.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = check(&p, &["--baseline", "base.toml"]);
    assert_eq!(code, 0, "{out}{err}");
    p.write(
        "app.py",
        &format!("{APP}\n\ndef again(m: Model) -> None:\n    m.value = 3\n"),
    );
    let (code, out, err) = check(&p, &["--baseline", "base.toml"]);
    assert_eq!(code, 1, "{out}{err}");
}

#[test]
fn a_report_an_inline_suppression_hides_does_not_fail() {
    let p = Project::new("fail_suppressed");
    p.write("pyproject.toml", TWO_TABLES).write(
        "app.py",
        "class Model:\n    def __init__(self) -> None:\n        self.value = 0\n        self.other = 0\n\n\ndef writes(m: Model) -> None:\n    m.value = 1  # heki: ignore[MUT201]\n",
    );
    let (code, out, err) = check(&p, &[]);
    assert_eq!(code, 0, "{out}{err}");
    p.write(
        "app.py",
        "class Model:\n    def __init__(self) -> None:\n        self.value = 0\n        self.other = 0\n\n\ndef writes(m: Model) -> None:\n    m.value = 1\n",
    );
    assert_eq!(check(&p, &[]).0, 1);
}

#[test]
fn touched_fails_on_the_reports_it_shows() {
    let p = Project::new("fail_touched");
    p.write("pyproject.toml", TWO_TABLES)
        .write(
            "model.py",
            "class Model:\n    def __init__(self) -> None:\n        self.value = 0\n        self.other = 0\n",
        )
        .write(
            "bad.py",
            "from model import Model\n\n\ndef writes(m: Model) -> None:\n    m.value = 1\n",
        )
        .write("clean.py", "def fine() -> int:\n    return 1\n");
    let (code, out, err) = check(&p, &["--touched", "bad.py"]);
    assert_eq!(code, 1, "{out}{err}");
    // The report is not in a touched file: the run shows nothing, and says that it hides one
    // that would fail.
    let (code, out, err) = check(&p, &["--touched", "clean.py"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(err.contains("would fail the run are not shown"), "{err}");
}

#[test]
fn the_closing_note_counts_only_the_reports_that_do_not_fail() {
    let p = Project::new("fail_note");
    p.write("pyproject.toml", TWO_TABLES).write(
        "app.py",
        &format!("{TWO_TABLES_APP}\n\ndef writes_gate(m: Model) -> None:\n    m.value = 1\n"),
    );
    let (code, _, err) = check(&p, &[]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("heki check does not fail on 1 report(s) shown now"),
        "{err}"
    );
    p.write(
        "app.py",
        TWO_TABLES_APP
            .replace("m.other = 1", "m.value = 1")
            .as_str(),
    );
    let (code, _, err) = check(&p, &[]);
    assert_eq!(code, 1, "{err}");
    assert!(!err.contains("heki check does not fail on"), "{err}");
}

#[test]
fn fail_takes_a_boolean() {
    let kind = &KINDS[0];
    let p = project("fail_value", kind, "fail = \"yes\"\n");
    let (code, out, err) = check(&p, &[]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("fail"), "{err}");
}

#[test]
fn watch_exits_with_1_on_a_report_of_a_table_with_fail_true() {
    for (fail, expected) in [
        ("fail = false\n", Some(0)),
        ("", Some(1)),
        ("fail = true\n", Some(1)),
    ] {
        let p = project("fail_watch", &KINDS[0], fail);
        let out = common::heki_command()
            .args(["check", "--watch"])
            .current_dir(&p.dir)
            .env("HEKI_WATCH_MAX_RUNS", "0")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), expected, "{fail:?}");
    }
}

#[test]
fn a_producer_gates_the_reports_of_what_it_names() {
    for (producer, expected) in [("app.load", 1), ("other.load", 0)] {
        let p = Project::new("fail_producer_module");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"o\"\nproducers = [\"{producer}\"]\nfail = {}\n",
                producer == "app.load"
            ),
        )
        .write("app.py", SHARED);
        let (code, out, err) = check(&p, &[]);
        assert_eq!(code, expected, "{producer}: {out}{err}");
    }
}

/// Two `readonly-returns` tables over `store.load`: `shallow`, and `deep` with `deep = true`;
/// `fail` names the one with `fail = true` (`"none"`: neither).
fn two_readonly_tables(fail: &str) -> String {
    let line = |name: &str| {
        if name == fail {
            "fail = true\n"
        } else {
            "fail = false\n"
        }
    };
    format!(
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"shallow\"\nproducers = [\"store.load\"]\n{}\n[[tool.heki.readonly-returns]]\nname = \"deep\"\nproducers = [\"store.load\"]\ndeep = true\n{}",
        line("shallow"),
        line("deep"),
    )
}

const STORE: &str = r#"def load() -> dict[str, list[int]]:
    return {}


def find() -> dict[str, list[int]]:
    return load()


def items() -> list[int]:
    return load()["items"]


def put(d: dict[str, list[int]]) -> None:
    d["x"] = [1]


def fill(d: dict[str, list[int]]) -> None:
    d["items"].append(1)
"#;

/// A change of the shared result, which both tables protect, and one below it, which only the
/// deep table does: directly, through a wrapper in another module, and through a helper the
/// value is handed to.
const CHANGES: &[(&str, bool)] = &[
    ("d = load()\n    d[\"x\"] = [1]", true),
    ("d = load()\n    d[\"items\"].append(1)", false),
    ("d = find()\n    d[\"x\"] = [1]", true),
    ("d = find()\n    d[\"items\"].append(1)", false),
    ("xs = items()\n    xs.append(1)", false),
    ("put(load())", true),
    ("fill(load())", false),
];

#[test]
fn a_readonly_report_fails_the_run_only_for_the_tables_whose_depth_covers_the_change() {
    for (change, at_the_top) in CHANGES {
        for failing in ["none", "shallow", "deep"] {
            let p = Project::new("fail_readonly_depth");
            p.write("pyproject.toml", &two_readonly_tables(failing))
                .write("store.py", STORE)
                .write(
                    "use.py",
                    &format!(
                        "from store import fill, find, items, load, put\n\n\ndef change() -> None:\n    {change}\n"
                    ),
                );
            let (code, out, err) = check(&p, &["--output-format", "json"]);
            let found = reports(&out);
            assert!(
                found
                    .iter()
                    .any(|d| d["rule_code"] == "MUT202" && d["path"] == "use.py"),
                "{change}: {out}{err}"
            );
            let expected = i32::from(failing == "deep" || failing == "shallow" && *at_the_top);
            assert_eq!(code, expected, "{change} ({failing} fails): {out}{err}");
        }
    }
}

#[test]
fn a_producer_in_a_submodule_is_not_one_of_a_name_of_its_package() {
    let p = Project::new("fail_readonly_submodule");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"package\"\nproducers = [\"pkg.load_top\"]\nfail = true\n\n[[tool.heki.readonly-returns]]\nname = \"sub\"\nproducers = [\"pkg.sub.load\"]\nfail = false\n",
    )
    .write(
        "pkg/__init__.py",
        "def load_top() -> dict[str, int]:\n    return {}\n",
    )
    .write("pkg/sub.py", "def load() -> dict[str, int]:\n    return {}\n")
    .write(
        "use.py",
        "from pkg.sub import load\n\n\ndef change() -> None:\n    d = load()\n    d[\"x\"] = 1\n",
    );
    let (code, out, err) = check(&p, &["--output-format", "json"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(reports(&out).len(), 1, "{out}");
    p.write(
        "use.py",
        "from pkg import load_top\n\n\ndef change() -> None:\n    d = load_top()\n    d[\"x\"] = 1\n",
    );
    let (code, out, err) = check(&p, &["--output-format", "json"]);
    assert_eq!(code, 1, "{out}{err}");
}

#[test]
fn a_value_from_either_of_two_producers_fails_the_run_when_either_table_says_so() {
    const APP: &str = "def load_a() -> dict[str, int]:\n    return {}\n\n\ndef load_b() -> dict[str, int]:\n    return {}\n\n\ndef change(flag: bool) -> None:\n    if flag:\n        d = load_a()\n    else:\n        d = load_b()\n    d[\"x\"] = 1\n";
    for (fail_a, fail_b, expected) in [
        ("fail = false\n", "fail = false\n", 0),
        ("fail = true\n", "fail = false\n", 1),
        ("fail = false\n", "fail = true\n", 1),
        ("", "fail = false\n", 1),
    ] {
        let p = Project::new("fail_readonly_either");
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.readonly-returns]]\nname = \"a\"\nproducers = [\"app.load_a\"]\n{fail_a}\n[[tool.heki.readonly-returns]]\nname = \"b\"\nproducers = [\"app.load_b\"]\n{fail_b}"
            ),
        )
        .write("app.py", APP);
        let (code, out, err) = check(&p, &["--output-format", "json"]);
        assert_eq!(reports(&out).len(), 1, "{out}");
        assert_eq!(code, expected, "{fail_a:?} {fail_b:?}: {out}{err}");
    }
}
