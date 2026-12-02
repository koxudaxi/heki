//! The special methods an operation runs on an instance of a project class are calls for every
//! rule, whichever rules are selected: the reports of `MUT113` and `EFF114` are the same with
//! and without `EFF101` selected, end to end through the real binary.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, select: &str) -> Vec<Value> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", select]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(rule, line, qualname)` of the diagnostics of `rule`.
fn found(diags: &[Value], rule: &str) -> Vec<(String, u64, String)> {
    diags
        .iter()
        .filter(|d| d["rule_code"] == rule)
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// `to_sets` reads `self[x]`, which compresses a path: it writes `parents` while the loop
/// iterates it.
const UNION_FIND: &str = r#"class UnionFind:
    def __init__(self) -> None:
        self.parents: dict[str, str] = {}

    def __getitem__(self, x: str) -> str:
        root = x
        while self.parents.get(root, root) != root:
            root = self.parents[root]
        self.parents[x] = root
        return root

    def to_sets(self) -> dict[str, list[str]]:
        sets: dict[str, list[str]] = {}
        for x in self.parents:
            _ = self[x]
            sets.setdefault(x, []).append(x)
        return sets
"#;

/// The `except` body runs a `with` whose `__exit__` always raises, so the clause never goes on
/// with a value.
const REMAINS_RAISED: &str = r#"class safe_reraise:
    def __enter__(self) -> None:
        return None

    def __exit__(self, *exc: object) -> None:
        raise RuntimeError("raised again")


def depth(tree: dict[str, object]) -> int:
    try:
        return 1 + max((depth(v) for v in tree.values() if isinstance(v, dict)), default=0)
    except Exception:
        with safe_reraise():
            pass
        return 0
"#;

#[test]
fn mut113_reports_the_same_with_and_without_eff101_selected() {
    let p = Project::new("special_methods_any_selection_mut113");
    p.write("pkg/__init__.py", "");
    p.write("pkg/uf.py", UNION_FIND);
    let alone = found(&diagnostics(&p, "MUT113"), "MUT113");
    let with_eff101 = found(&diagnostics(&p, "MUT113,EFF101"), "MUT113");
    assert_eq!(
        alone,
        vec![("MUT113".to_owned(), 15, "UnionFind.to_sets".to_owned())]
    );
    assert_eq!(alone, with_eff101);
}

#[test]
fn eff114_follows_a_with_whose_exit_always_raises_with_and_without_eff101_selected() {
    let p = Project::new("special_methods_any_selection_eff114");
    p.write("pkg/__init__.py", "");
    p.write("pkg/depth.py", REMAINS_RAISED);
    let alone = found(&diagnostics(&p, "EFF114"), "EFF114");
    let with_eff101 = found(&diagnostics(&p, "EFF114,EFF101"), "EFF114");
    assert_eq!(alone, Vec::new());
    assert_eq!(alone, with_eff101);
}
