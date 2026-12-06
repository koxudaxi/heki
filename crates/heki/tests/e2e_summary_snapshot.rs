//! `heki snapshot --write` and `MUT103` on modules with stubs and on projects that do not fully
//! parse (end to end, through the real binary).

mod common;

use common::Project;
use serde_json::Value;

fn mut103(p: &Project) -> Vec<(String, String)> {
    let (code, stdout, stderr) = p.check(&["--select", "MUT103", "--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn snapshot(p: &Project) -> Value {
    serde_json::from_str(&p.read(".heki-summary-snapshot.json")).unwrap()
}

#[test]
fn a_stub_naming_positional_only_parameters_differently_keeps_the_snapshot_valid() {
    let p = Project::new("snapshot_stub_names");
    p.write("mod.py", "def fill(items, /):\n    items.append(1)\n")
        .write("mod.pyi", "def fill(buffer: list[int], /) -> None: ...\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    // The implementation names the parameter.
    assert_eq!(
        snapshot(&p)["functions"]["mod:fill"],
        serde_json::json!({"mutates_params": ["items"]})
    );
    assert_eq!(mut103(&p), vec![]);
    // A new effect is still a regression, reported once, in the implementation.
    p.write(
        "mod.py",
        "import time\n\n\ndef fill(items, /):\n    items.append(1)\n    time.sleep(1)\n",
    );
    assert_eq!(
        mut103(&p),
        vec![(
            "mod.py".to_owned(),
            "transitive_exec_effects:sleep".to_owned()
        )]
    );
}

#[test]
fn a_snapshot_is_not_rewritten_while_a_module_cannot_be_analyzed() {
    let p = Project::new("snapshot_partial");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs):\n    xs.append(1)\n");
    let (code, _, stderr) = p.heki(&["snapshot", "--write", "--color", "always"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.starts_with("\x1b[1mWrote summary snapshot ")
            && stderr.ends_with(" (2 function(s)).\x1b[0m\n"),
        "{stderr}"
    );
    let before = p.read(".heki-summary-snapshot.json");

    p.write("b.py", "def fb(xs:\n");
    let (code, _, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 2);
    assert!(
        stderr.contains("summary snapshot")
            && stderr.contains("not written")
            && stderr.contains("syntax error"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);
    let left: Vec<_> = (std::fs::read_dir(&p.dir).unwrap())
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert!(left.is_empty(), "{left:?}");

    // Once the module parses again, its functions are still checked against their entries.
    p.write(
        "b.py",
        "import time\n\n\ndef fb(xs):\n    xs.append(1)\n    time.sleep(1)\n",
    );
    assert_eq!(
        mut103(&p),
        vec![(
            "b.py".to_owned(),
            "transitive_exec_effects:sleep".to_owned()
        )]
    );
}

#[test]
fn printing_a_snapshot_names_a_file_that_does_not_parse_by_its_report_and_exits_with_0() {
    let p = Project::new("snapshot_print_invalid_syntax");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs:\n");
    let (code, stdout, stderr) = p.heki(&["snapshot"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stdout.contains("\"a:fa\"") && !stdout.contains("fb"),
        "{stdout}"
    );
    assert!(
        stderr.starts_with("b.py:2:1: invalid-syntax [error] syntax error: "),
        "{stderr}"
    );
    assert!(!stderr.contains("error: b.py"), "{stderr}");
}

#[test]
fn a_refused_write_names_a_file_that_does_not_parse_by_its_report() {
    let p = Project::new("snapshot_write_invalid_syntax");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("b.py", "def fb(xs:\n");
    let (code, stdout, stderr) = p.heki(&["snapshot", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("not written: 1 file(s) could not be analyzed")
            && stderr.contains("b.py:2:1: invalid-syntax [error] syntax error: "),
        "{stderr}"
    );
    assert!(!p.dir.join(".heki-summary-snapshot.json").exists());
}

#[cfg(unix)]
#[test]
fn a_file_that_cannot_be_read_still_fails_a_snapshot() {
    use std::os::unix::fs::PermissionsExt as _;
    let p = Project::new("snapshot_unreadable");
    p.write("a.py", "def fa(xs):\n    xs.append(1)\n")
        .write("locked.py", "x = 1\n");
    let locked = p.dir.join("locked.py");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let (code, stdout, stderr) = p.heki(&["snapshot"]);
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{stderr}");
    assert!(stdout.contains("\"a:fa\""), "{stdout}");
    assert!(stderr.starts_with("error: locked.py"), "{stderr}");
}

fn recorded(p: &Project) -> Vec<String> {
    let snapshot = snapshot(p);
    snapshot["functions"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect()
}

/// Two packages, `orders` and `billing`, each with one public function.
fn two_packages(name: &str) -> Project {
    let p = Project::new(name);
    p.write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "def place(items):\n    items.append(1)\n\n\ndef cancel(items):\n    return len(items)\n",
        )
        .write("billing/__init__.py", "")
        .write("billing/charge.py", "def charge(amounts):\n    return sum(amounts)\n");
    p
}

#[test]
fn a_write_over_one_package_keeps_the_records_of_the_others() {
    let p = two_packages("snapshot_one_package");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);

    // `billing` gains an effect; `orders` gains one on purpose and loses `cancel`.
    p.write(
        "billing/charge.py",
        "def charge(amounts):\n    amounts.append(0)\n    return sum(amounts)\n",
    )
    .write(
        "orders/api.py",
        "import time\n\n\ndef place(items):\n    items.append(1)\n    time.sleep(1)\n",
    );
    let (code, _, stderr) = p.heki(&["snapshot", "./orders/", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(
        stderr.contains("(2 function(s), 1 kept from modules the run did not analyze)"),
        "{stderr}"
    );
    assert_eq!(recorded(&p), ["billing.charge:charge", "orders.api:place"]);
    assert_eq!(
        snapshot(&p)["functions"]["billing.charge:charge"],
        serde_json::json!({})
    );

    // The regression in `billing` still fails the check.
    let (code, stdout, _) = p.check(&["--select", "MUT103"]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(
        mut103(&p),
        vec![(
            "billing/charge.py".to_owned(),
            "mutates_params:amounts".to_owned()
        )]
    );
}

#[test]
fn a_write_over_the_whole_project_drops_the_records_of_deleted_code() {
    let p = two_packages("snapshot_deleted_code");
    p.write("orders/old.py", "def legacy(items):\n    items.clear()\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    std::fs::remove_file(p.dir.join("orders/old.py")).unwrap();

    // A run over part of the project cannot tell a deleted module from one it left out.
    assert_eq!(p.heki(&["snapshot", "orders", "--write"]).0, 0);
    assert_eq!(
        recorded(&p),
        [
            "billing.charge:charge",
            "orders.api:cancel",
            "orders.api:place",
            "orders.old:legacy"
        ]
    );
    // A file names what is shown: the run still analyzes the whole project.
    let (code, _, stderr) = p.heki(&["snapshot", "orders/api.py", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("(3 function(s))."), "{stderr}");
    assert_eq!(
        recorded(&p),
        [
            "billing.charge:charge",
            "orders.api:cancel",
            "orders.api:place"
        ]
    );
}

#[test]
fn a_write_over_one_package_starts_the_snapshot_or_refuses_one_it_cannot_read() {
    let p = two_packages("snapshot_package_first");
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stderr.contains("(2 function(s))."), "{stderr}");
    assert_eq!(recorded(&p), ["orders.api:cancel", "orders.api:place"]);

    let unreadable = "{\"version\": 0, \"functions\": {}}\n";
    p.write(".heki-summary-snapshot.json", unreadable);
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(stderr.contains("version 0"), "{stderr}");
    assert_eq!(p.read(".heki-summary-snapshot.json"), unreadable);
}

#[test]
fn a_write_over_one_package_is_refused_while_it_imports_another_left_out() {
    let p = Project::new("snapshot_across_packages");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "from billing.charge import charge\n\n\ndef place(items):\n    charge(items)\n",
        );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let before = p.read(".heki-summary-snapshot.json");

    // Without `billing`, the record of `place` would lose the change of `items`.
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("not written")
            && stderr.contains("`billing.charge` (billing/charge.py)")
            && stderr.contains("name their directories too"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);

    let (code, _, stderr) = p.heki(&["snapshot", "orders", "billing", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    assert_eq!(
        snapshot(&p)["functions"]["orders.api:place"],
        serde_json::json!({"mutates_params": ["items"]})
    );
    assert_eq!(mut103(&p), vec![]);
}

#[test]
fn a_write_over_one_package_is_refused_while_it_imports_another_by_name() {
    let p = Project::new("snapshot_across_packages_by_name");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write("orders/util.py", "def f():\n    return 1\n");
    let place = |import: &str, call: &str| {
        format!("{import}\n\n\ndef place(items):\n    {call}.charge(items)\n")
    };
    let loading_billing = [
        place(
            "import importlib",
            "importlib.import_module(\"billing.charge\")",
        ),
        place(
            "import importlib as il",
            "il.import_module(\"billing.charge\")",
        ),
        place(
            "from importlib import import_module",
            "import_module(\"billing.charge\")",
        ),
        place(
            "import sys",
            "__import__(\"billing.charge\") and sys.modules[\"billing.charge\"]",
        ),
        place(
            "import importlib",
            "importlib.import_module(\".charge\", \"billing\")",
        ),
        place(
            "import importlib\n\nNAME = \"billing.charge\"",
            "importlib.import_module(NAME)",
        ),
    ];
    for source in &loading_billing {
        p.write("orders/api.py", source);
        let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
        assert_eq!(code, 2, "{source}\n{stderr}");
        assert!(
            stderr.contains("not written")
                && stderr.contains("`billing.charge` (billing/charge.py)"),
            "{source}\n{stderr}"
        );
        assert!(
            !p.dir.join(".heki-summary-snapshot.json").exists(),
            "{source}"
        );
    }
    // A module of the written paths, or one outside the project, leaves nothing out. Neither
    // does a name the code does not fix (a parameter, an f-string): it may be any module.
    for argument in ["\"orders.util\"", "\"json\"", "name", "f\"billing.{name}\""] {
        let source = format!(
            "import importlib\n\n\ndef place(name):\n    return importlib.import_module({argument})\n"
        );
        p.write("orders/api.py", &source);
        let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
        assert_eq!(code, 0, "{source}\n{stderr}");
    }
}

// Windows file names cannot hold `:`, so a module named with a colon exists only on Unix.
#[cfg(unix)]
#[test]
fn a_partial_write_drops_the_records_of_a_removed_function_in_a_module_named_with_a_colon() {
    let p = Project::new("snapshot_colon_module");
    p.write("orders/__init__.py", "")
        .write("orders/a:b.py", "def cancel(xs):\n    xs.append(1)\n");
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    assert!(p.read(".heki-summary-snapshot.json").contains("a:b:cancel"));

    p.write("orders/a:b.py", "def keep(xs):\n    xs.append(1)\n");
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read(".heki-summary-snapshot.json");
    assert!(
        written.contains("a:b:keep") && !written.contains("a:b:cancel"),
        "{written}"
    );
}

#[test]
fn a_partial_write_is_refused_when_the_check_for_left_out_imports_cannot_finish() {
    let p = Project::new("snapshot_census_stops");
    p.write("billing/__init__.py", "")
        .write(
            "billing/charge.py",
            "def charge(amounts):\n    amounts.append(0)\n",
        )
        .write("orders/__init__.py", "")
        .write(
            "orders/api.py",
            "from billing.charge import charge\n\n\ndef place(items):\n    charge(items)\n",
        );
    assert_eq!(p.heki(&["snapshot", "--write"]).0, 0);
    let before = p.read(".heki-summary-snapshot.json");

    // The walk stops in `aa_data/` after 10,000 entries, before it reaches `billing/`.
    for i in 0..10_000 {
        p.write(&format!("aa_data/f{i:05}.txt"), "");
    }
    let (code, _, stderr) = p.heki(&["snapshot", "orders", "--write"]);
    assert_eq!(code, 2, "{stderr}");
    assert!(
        stderr.contains("not written")
            && stderr.contains("could not finish")
            && stderr.contains("write from the project root"),
        "{stderr}"
    );
    assert_eq!(p.read(".heki-summary-snapshot.json"), before);
}
