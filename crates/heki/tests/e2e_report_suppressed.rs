//! `heki check --report-suppressed`: the reports that inline suppressions hid, in a JSON file.

mod common;

use common::Project;
use serde_json::{Value, json};

/// A blocking call in `async def` (`EFF101`, exact and on by default) under each kind of
/// suppression, and the comments that hid nothing.
const SUPPRESSED: &str = "\
import time


async def handler():
    time.sleep(1)  # heki: ignore[EFF101]
    time.sleep(2)  # noqa: EFF101
    time.sleep(3)  # noqa
    time.sleep(4)  # heki: ignore
    a = 1  # heki: ignore[EFF101]
    b = 2  # noqa: F401
";

const LOUD: &str = "\
import time


async def loud():
    time.sleep(1)
";

fn project(name: &str, source: &str) -> Project {
    let p = Project::new(name);
    p.write("a.py", source);
    p
}

/// The document `--report-suppressed out.json` wrote, and the run's exit code.
fn report(p: &Project, args: &[&str]) -> (i32, Value) {
    let mut all = vec!["check", "--report-suppressed", "out.json"];
    all.extend_from_slice(args);
    let (code, _, stderr) = p.heki(&all);
    assert!(code <= 1, "{stderr}");
    let text = p.read("out.json");
    (
        code,
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}")),
    )
}

/// `(file, line, kind)` of each entry: the report's line and the directive's kind.
fn listed(doc: &Value) -> Vec<(String, u64, String)> {
    doc["suppressed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["file"].as_str().unwrap().to_owned(),
                e["line"].as_u64().unwrap(),
                e["directive"]["kind"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn a_heki_ignore_that_hid_a_report_is_listed_and_the_run_passes() {
    let p = project(
        "rs_heki_ignore",
        "import time\n\n\nasync def f():\n    time.sleep(1)  # heki: ignore[EFF101]\n",
    );
    let (code, doc) = report(&p, &[]);
    assert_eq!(code, 0);
    assert_eq!(
        doc,
        json!({
            "schema_version": 1,
            "suppressed": [{
                "key": {
                    "path": "a.py",
                    "qualname": "f",
                    "rule_code": "EFF101",
                    "target": "time.sleep",
                },
                "sites": 1,
                "code": "EFF101",
                "file": "a.py",
                "function": "f",
                "target": "time.sleep",
                "line": 5,
                "column": 5,
                "directive": {"kind": "heki-ignore", "file": "a.py", "line": 5, "column": 20},
            }],
        })
    );
}

#[test]
fn each_kind_of_directive_is_named_and_what_hid_nothing_is_not_listed() {
    let p = project("rs_kinds", SUPPRESSED);
    let (code, doc) = report(&p, &[]);
    assert_eq!(code, 0);
    // Not listed: the `heki: ignore[EFF101]` on a line without a report (line 9), and the Ruff-only
    // `noqa: F401` (line 10).
    let want = |line, kind: &str| ("a.py".to_owned(), line, kind.to_owned());
    assert_eq!(
        listed(&doc),
        [
            want(5, "heki-ignore"),
            want(6, "noqa-code"),
            want(7, "noqa-bare"),
            want(8, "heki-ignore-bare"),
        ]
    );
    // An unused directive stays out of it when `report-unused-suppressions` reports it.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nreport-unused-suppressions = true\n",
    );
    let (code, doc) = report(&p, &[]);
    assert_eq!(code, 1);
    assert_eq!(listed(&doc).len(), 4);
}

#[test]
fn a_ruff_only_noqa_hides_nothing() {
    let p = project(
        "rs_ruff_only",
        "import time\n\n\nasync def f():\n    time.sleep(1)  # noqa: F401\n",
    );
    let (code, doc) = report(&p, &[]);
    assert_eq!(code, 1);
    assert_eq!(doc, json!({"schema_version": 1, "suppressed": []}));
}

#[test]
fn the_file_is_the_same_next_to_every_output_format_and_on_every_run() {
    let p = project("rs_formats", SUPPRESSED);
    p.write("b.py", LOUD);
    let (_, first) = report(&p, &[]);
    let bytes = p.read("out.json");
    for format in ["full", "concise", "json", "github", "sarif"] {
        let (code, _) = report(&p, &["--output-format", format]);
        assert_eq!(code, 1, "{format}");
        assert_eq!(p.read("out.json"), bytes, "{format}");
    }
    assert_eq!(first["suppressed"].as_array().unwrap().len(), 4);
}

#[test]
fn entries_are_sorted_by_file_then_function() {
    let p = project("rs_sorted", SUPPRESSED);
    let hidden = "import time\n\n\nasync def z():\n    time.sleep(1)  # noqa\n";
    p.write("0.py", hidden);
    p.write("sub/b.py", hidden);
    let (_, doc) = report(&p, &[]);
    let files: Vec<String> = listed(&doc).into_iter().map(|e| e.0).collect();
    assert_eq!(
        files,
        ["0.py", "a.py", "a.py", "a.py", "a.py", "sub/b.py"],
        "{doc}"
    );
}

#[test]
fn a_path_that_cannot_be_written_exits_with_2() {
    let p = project("rs_unwritable", SUPPRESSED);
    let (code, _, stderr) = p.heki(&["check", "--report-suppressed", "missing/dir/out.json"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("cannot write the file"), "{stderr}");
}

#[test]
fn modes_the_file_cannot_describe_are_refused() {
    let p = project("rs_conflicts", SUPPRESSED);
    for flag in [
        "--watch",
        "--update-baseline",
        "--fix",
        "--diff",
        "--generate-prompt",
    ] {
        let (code, _, stderr) = p.heki(&["check", "--report-suppressed", "out.json", flag]);
        assert_eq!(code, 2, "{flag}: {stderr}");
        assert!(stderr.contains("cannot be used with"), "{flag}: {stderr}");
    }
}

#[test]
fn touched_lists_what_the_run_shows() {
    let p = project("rs_touched", SUPPRESSED);
    p.write(
        "b.py",
        "import time\n\n\nasync def g():\n    time.sleep(1)  # noqa\n",
    );
    let (_, all) = report(&p, &[]);
    assert_eq!(listed(&all).len(), 5);
    let (_, only_b) = report(&p, &["--touched", "b.py"]);
    assert_eq!(
        listed(&only_b),
        [("b.py".to_owned(), 5, "noqa-bare".to_owned())]
    );
    // `b.py` is analyzed too, and a PATHS file selects the reports like `--touched`.
    let (_, only_a) = report(&p, &["a.py"]);
    assert_eq!(listed(&only_a).len(), 4);
}

#[test]
fn a_baseline_changes_nothing_in_it() {
    let p = project("rs_baseline", SUPPRESSED);
    p.write("b.py", LOUD);
    let (code, _, stderr) = p.heki(&["check", "--baseline", "base.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, with) = report(&p, &["--baseline", "base.toml"]);
    assert_eq!(code, 0);
    p.write("base.toml", "version = 3\n");
    let (code, without) = report(&p, &["--baseline", "base.toml"]);
    assert_eq!(code, 1);
    assert_eq!(with, without);
    assert_eq!(listed(&with).len(), 4);
}

#[test]
fn multi_site_suppressed_report_records_its_site_count() {
    let p = Project::new("rs_multi_site");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.read-owners]]\nname = \"readers\"\n\
         targets = [\"Model.value\"]\nallowed-readers = [\"app.Store.*\"]\n",
    )
    .write(
        "app.py",
        "class Model:\n    def __init__(self) -> None:\n        self.value = 0\n\n\n\
         def _peek(m: Model) -> int:\n    return m.value + m.value\n\n\n\
         def run(m: Model) -> int:\n    return _peek(m)  # heki: ignore[MUT203]\n",
    );
    let (code, doc) = report(&p, &["--select", "MUT203"]);
    assert_eq!(code, 0);
    let entries = doc["suppressed"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{doc}");
    assert_eq!(entries[0]["sites"], 2, "{doc}");
    assert_eq!(
        entries[0]["key"],
        json!({
            "path": "app.py",
            "qualname": "run",
            "rule_code": "MUT203",
            "target": "app.Model.value",
        })
    );
}

#[test]
fn group_rule_suppressed_report_uses_empty_key_path_and_display_file() {
    let p = Project::new("rs_group_rule");
    // `IMP101` reports at the import in `b.py` that closes the cycle back to `a`.
    p.write("a.py", "from b import g\n\n\ndef f():\n    return g\n")
        .write(
            "b.py",
            "from a import f  # heki: ignore[IMP101]\n\n\ndef g():\n    return f\n",
        );
    let (code, doc) = report(&p, &["--select", "IMP101"]);
    assert_eq!(code, 0);
    let entries = doc["suppressed"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "{doc}");
    assert_eq!(
        entries[0]["key"],
        json!({
            "path": "",
            "qualname": "",
            "rule_code": "IMP101",
            "target": "a, b",
        })
    );
    assert_eq!(entries[0]["sites"], 1);
    assert_eq!(entries[0]["file"], "b.py");
    assert_eq!(entries[0]["function"], Value::Null);
    assert_eq!(entries[0]["code"], "IMP101");
    assert_eq!(entries[0]["target"], "a, b");
}

#[test]
fn zero_site_duplicate_reached_entry_is_omitted() {
    let p = Project::new("rs_zero_site");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"store-items\"\n\
         targets = [\"pkg.store.Store._items\"]\nallowed-writers = [\"pkg.store.Store.*\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"store-private\"\n\
         targets = [{ classes = \"pkg.store.Store\", attributes = \"_[!_]*\" }]\n\
         allowed-writers = [\"pkg.store.Store.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "class Store:\n    def __init__(self) -> None:\n        self._items: list[str] = []\n        self._count = 0\n",
    )
    .write(
        "pkg/app.py",
        "from pkg.store import Store\n\n\n\
         def _reset(store: Store) -> None:\n    store._items = []\n    store._count = 0\n\n\n\
         def clear(store: Store) -> None:\n    _reset(store)  # heki: ignore[MUT201]\n",
    );
    let (code, doc) = report(&p, &[]);
    assert_eq!(code, 0);
    let entries = doc["suppressed"].as_array().unwrap();
    let targets: Vec<(&str, u64)> = entries
        .iter()
        .map(|e| {
            (
                e["key"]["target"].as_str().unwrap(),
                e["sites"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        targets,
        [("pkg.store.Store._count", 1), ("pkg.store.Store._items", 1)],
        "{doc}"
    );
}

#[test]
fn touched_keeps_suppressed_member_when_overlapping_sibling_is_filtered_out() {
    let p = Project::new("rs_touched_overlap");
    // `pkg.store.Store._*` sorts before `pkg.store.Store._items`, so `count_reached_once` assigns
    // `_items`'s sites to the wider `store-private` report and zeroes `_items` on `store-items`.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"store-private\"\n\
         targets = [\"pkg.store.Store._*\"]\n\
         allowed-writers = [\"pkg.store.Store.*\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"store-items\"\n\
         targets = [\"pkg.store.Store._items\"]\nallowed-writers = [\"pkg.store.Store.*\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/store.py",
        "class Store:\n    def __init__(self) -> None:\n        self._items: list[str] = []\n        self._count = 0\n",
    )
    .write(
        "pkg/items_helper.py",
        "from pkg.store import Store\n\n\n\
         def _write_items_leaf(store: Store) -> None:\n    store._items = []\n    store._items.append(\"x\")\n\n\n\
         def _write_items(store: Store) -> None:\n    _write_items_leaf(store)\n",
    )
    .write(
        "pkg/app.py",
        "from pkg.items_helper import _write_items\nfrom pkg.store import Store\n\n\n\
         def _reset(store: Store) -> None:\n    store._count = 0\n    _write_items(store)\n\n\n\
         def clear(store: Store) -> None:\n    _reset(store)  # heki: ignore[MUT201]\n\n\n\
         def clear_count(store: Store) -> None:\n    store._count = 1  # heki: ignore[MUT201]\n",
    );
    // Without `--touched`, both members are listed once each with their true site counts.
    let (code, all) = report(&p, &[]);
    assert_eq!(code, 0);
    let all_targets: Vec<(&str, u64)> = all["suppressed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["key"]["target"].as_str().unwrap(),
                e["sites"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        all_targets,
        [
            ("pkg.store.Store._count", 1),
            ("pkg.store.Store._items", 2),
            ("pkg.store.Store._count", 1),
        ],
        "{all}"
    );
    // With `--touched pkg/items_helper.py`, the wider `store-private` report whose chain ends in
    // `pkg/app.py` is filtered out, leaving only the narrower `store-items` report whose chain
    // crosses `pkg/items_helper.py`. Its sites must still be emitted, not dropped.
    let (code, touched) = report(&p, &["--touched", "pkg/items_helper.py"]);
    assert_eq!(code, 0);
    let touched_targets: Vec<(&str, u64)> = touched["suppressed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["key"]["target"].as_str().unwrap(),
                e["sites"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        touched_targets,
        [("pkg.store.Store._items", 2)],
        "{touched}"
    );
}

#[test]
fn group_rule_entries_stay_ordered_by_display_file_beside_file_entries() {
    let p = Project::new("rs_group_file_order");
    p.write(
        "a.py",
        "import time\nfrom c import g\n\n\nasync def f():\n    time.sleep(1)  # heki: ignore[EFF101]\n    return g\n",
    )
    .write(
        "c.py",
        "from a import f  # heki: ignore[IMP101]\n\n\ndef g():\n    return f\n",
    )
    .write(
        "z.py",
        "import time\n\n\nasync def h():\n    time.sleep(1)  # heki: ignore[EFF101]\n",
    );
    let (code, doc) = report(&p, &["--select", "EFF101,IMP101"]);
    assert_eq!(code, 0);
    let files: Vec<(&str, &str)> = doc["suppressed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["file"].as_str().unwrap(), e["code"].as_str().unwrap()))
        .collect();
    assert_eq!(
        files,
        [("a.py", "EFF101"), ("c.py", "IMP101"), ("z.py", "EFF101")],
        "{doc}"
    );
}
