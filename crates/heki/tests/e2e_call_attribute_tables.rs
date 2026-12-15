//! An attribute table as a target of `call-owners`: it names the methods the classes it selects
//! define whose names match `attributes`, so one group is the targets of the three owner kinds.

mod common;

use common::Project;

const STORE: &str = r#"class Store:
    def __init__(self) -> None:
        self._items: list[str] = []
        self._count = 0

    def _bump(self) -> None:
        self._count += 1

    def _reset(self) -> None:
        self._count = 0

    def add(self, item: str) -> None:
        self._items.append(item)
        self._bump()
"#;

const APP: &str = r#"from pkg.core.store import Store


def poke(store: Store) -> int:
    store._bump()
    return store._count


def clear(store: Store) -> None:
    store._reset()
"#;

const GROUP: &str = r#"
[tool.heki.groups]
private = [{ classes = { modules = ["pkg.core.*"] }, attributes = "_[!_]*" }]

[[tool.heki.read-owners]]
name = "host-private-reads"
targets = ["@private"]
forbidden-readers = [{ modules = ["pkg.app"] }]
"#;

fn project(name: &str, calls: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n{GROUP}\n[[tool.heki.call-owners]]\nname = \"host-private-calls\"\n{calls}\nforbidden-callers = [{{ modules = [\"pkg.app\"] }}]\n\n[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/core/__init__.py", "")
    .write("pkg/core/store.py", STORE)
    .write("pkg/app.py", APP);
    p
}

fn lines(p: &Project, args: &[&str]) -> (i32, Vec<String>) {
    let mut all = vec!["--no-cache"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1 || code == 2, "{stdout}{stderr}");
    let text = if code == 2 { stderr } else { stdout };
    (code, text.lines().map(str::to_owned).collect())
}

fn calls(out: &[String]) -> Vec<&str> {
    out.iter()
        .filter(|l| l.contains("MUT204"))
        .map(String::as_str)
        .collect()
}

const TABLE: &str =
    "targets = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_[!_]*\" }]";
const FUNCTION: &str = "targets = [{ modules = [\"pkg.core.*\"], methods = \"_[!_]*\" }]";

#[test]
fn the_group_form_reports_what_the_function_table_reports() {
    let group = project("call_attr_group", "targets = [\"@private\"]");
    let function = project("call_attr_function", FUNCTION);
    let (_, by_group) = lines(&group, &[]);
    let (_, by_function) = lines(&function, &[]);
    assert_eq!(calls(&by_group), calls(&by_function));
    // Both private methods are called outside their module, and no data attribute is a target.
    assert_eq!(calls(&by_group).len(), 2, "{by_group:?}");
    assert!(
        calls(&by_group)
            .iter()
            .all(|l| l.contains("Store._bump") || l.contains("Store._reset"))
    );
}

#[test]
fn exclude_takes_methods_out() {
    let p = project(
        "call_attr_exclude",
        "targets = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_[!_]*\", exclude = [\"pkg.core.store.Store._reset\"] }]",
    );
    let (_, out) = lines(&p, &[]);
    let found = calls(&out);
    assert_eq!(found.len(), 1, "{out:?}");
    assert!(found[0].contains("Store._bump"), "{out:?}");
}

#[test]
fn a_key_is_refused_with_its_help() {
    let p = project(
        "call_attr_key",
        "targets = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_[!_]*\", key = \"a\" }]",
    );
    let (code, out) = lines(&p, &[]);
    assert_eq!(code, 2);
    assert!(
        out.join("\n")
            .contains("a call target names a method, not a key"),
        "{out:?}"
    );
}

/// An `exclude` entry naming a key (a table with `key`, a target ending in one, or one nested in
/// an `exclude` table) would leave the method selected, as a call names no key: it is refused as
/// a key of the table itself is.
#[test]
fn a_keyed_exclude_entry_is_refused() {
    let excluded = [
        r#"{ classes = "pkg.core.store.Store", attributes = "_reset", key = "a" }"#,
        r#"'pkg.core.store.Store._reset["a"]'"#,
        r#"{ classes = "pkg.core.store.Store", attributes = "_[!_]*", exclude = ["pkg.core.store.Store._bump['a']"] }"#,
    ];
    for (i, entry) in excluded.into_iter().enumerate() {
        let p = project(
            &format!("call_attr_exclude_key_{i}"),
            &format!(
                "targets = [{{ classes = {{ modules = [\"pkg.core.*\"] }}, attributes = \"_[!_]*\", exclude = [{entry}] }}]"
            ),
        );
        let (code, out) = lines(&p, &[]);
        assert_eq!(code, 2, "{entry}: {out:?}");
        assert!(
            out.join("\n").contains(
                "a call target names a method, not a key: remove the key from its `exclude` entry"
            ),
            "{entry}: {out:?}"
        );
    }
}

#[test]
fn a_group_with_a_key_is_refused_too() {
    let p = project("call_attr_group_key", "targets = [\"@keyed\"]");
    p.write(
        "pyproject.toml",
        &p.read("pyproject.toml").replace(
            "[tool.heki.groups]\n",
            "[tool.heki.groups]\nkeyed = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_items\", key = \"a\" }]\n",
        ),
    );
    let (code, out) = lines(&p, &[]);
    assert_eq!(code, 2, "{out:?}");
    assert!(out.join("\n").contains("not a key"), "{out:?}");
}

#[test]
fn data_attributes_are_no_targets_and_a_table_without_a_method_is_unmatched() {
    // `_items` and `_count` are data, so the table names no method.
    let p = project(
        "call_attr_data",
        "targets = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_[ic]*\" }]",
    );
    let (_, _, stderr) = p.check(&["--no-cache", "--select", "MUT204"]);
    assert!(stderr.contains("selects no method"), "{stderr}");
}

#[test]
fn a_table_that_names_a_method_is_matched_though_it_also_matches_data() {
    let p = project("call_attr_mixed", TABLE);
    let (_, _, stderr) = p.check(&["--no-cache", "--select", "MUT204"]);
    assert!(!stderr.contains("selects no"), "{stderr}");
}

#[test]
fn baseline_keys_are_the_same_in_both_forms() {
    let record = |name: &str, targets: &str| {
        let p = project(name, targets);
        let (code, _, stderr) = p.heki(&[
            "check",
            "--heuristic",
            "--no-cache",
            "--baseline",
            "base.toml",
            "--update-baseline",
        ]);
        assert_eq!(code, 0, "{stderr}");
        p.read("base.toml")
    };
    let group = record("call_attr_base_group", "targets = [\"@private\"]");
    let function = record("call_attr_base_function", FUNCTION);
    let keys = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|l| l.contains("MUT204"))
            .map(str::to_owned)
            .collect()
    };
    assert!(!keys(&group).is_empty(), "{group}");
    assert_eq!(keys(&group), keys(&function));
}

#[test]
fn a_glob_that_does_not_parse_is_a_configuration_error() {
    let p = project(
        "call_attr_bad_glob",
        "targets = [{ classes = { modules = [\"pkg.core.*\"] }, attributes = \"_[\" }]",
    );
    let (code, out) = lines(&p, &[]);
    assert_eq!(code, 2, "{out:?}");
    assert!(out.join("\n").contains("_["), "{out:?}");
}

#[test]
fn an_entry_that_is_neither_a_pattern_nor_a_table_says_what_is_taken() {
    let p = project("call_attr_number", "targets = [1]");
    let (code, out) = lines(&p, &[]);
    assert_eq!(code, 2, "{out:?}");
    assert!(
        out.join("\n")
            .contains("a function pattern, or a table selecting functions or methods"),
        "{out:?}"
    );
}
