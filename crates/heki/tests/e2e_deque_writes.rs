//! The methods that change a `collections.deque` or an `OrderedDict` in place count as writes
//! of the attribute that holds it, as the changing methods of a list, dict, or set do.

mod common;

use common::Project;
use serde_json::Value;

const CONFIG: &str = r#"[project]
name = "t"

[tool.heki.lint]
select = ["MUT201"]

[[tool.heki.write-owners]]
name = "box"
targets = ["Box.dq", "Box.od"]
allowed-writers = ["pkg.box.Box.*"]
"#;

const BOX: &str = r#"from collections import OrderedDict, deque


class Box:
    def __init__(self) -> None:
        self.dq: deque[int] = deque()
        self.od: OrderedDict[str, int] = OrderedDict()


def changes(box: Box) -> None:
    box.dq.appendleft(1)
    box.dq.extendleft([1])
    box.dq.popleft()
    box.dq.rotate(1)
    box.od.move_to_end("a")
    box.od.move_to_end("a", last=False)


def reads(box: Box) -> None:
    len(box.dq)
    box.dq[0]
    box.dq.count(1)
    list(box.od)
    box.od.get("a")
"#;

#[test]
fn deque_and_ordered_dict_changing_methods_are_writes() {
    let p = Project::new("deque_writes");
    p.write("pyproject.toml", CONFIG)
        .write("pkg/__init__.py", "")
        .write("pkg/box.py", BOX);
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<(u64, String, String)> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["rule_code"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let row = |line: u64, target: &str| (line, "MUT201".to_owned(), target.to_owned());
    assert_eq!(
        found,
        vec![
            row(11, "Box.dq"),
            row(12, "Box.dq"),
            row(13, "Box.dq"),
            row(14, "Box.dq"),
            row(15, "Box.od"),
            row(16, "Box.od"),
        ]
    );
}

const ENTRIES: &str = r#"from collections import OrderedDict


def build(headers):
    opts = OrderedDict()
    opts["headers"] = headers or {}
    opts["url"] = "/"
    opts.move_to_end("headers")
    opts["headers"]["Accept"] = "application/json"
    return opts
"#;

/// Reordering the entries of an `OrderedDict` keeps what is known of each entry.
#[test]
fn move_to_end_keeps_the_entries_known() {
    let p = Project::new("deque_writes_entries");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT112\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/m.py", ENTRIES);
    let (code, stdout, stderr) = p.check(&["--output-format", "concise"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    assert!(stdout.contains("m.py:9:5: MUT112"), "{stdout}");
}
