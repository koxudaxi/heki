//! The entries an items target or a container attribute target sees, end to end through the
//! real binary: the steps of a loop over a sequence container (an attribute holding a list or a
//! tuple, an instance of a project class deriving from `list`), also over a slice, a shallow
//! copy, `enumerate`, `reversed`, or `sorted` of it, and in comprehensions, while a loop over a
//! mapping steps over its keys; an item read under an `isinstance` test of the function's
//! parameter; and the constant keys a helper in another module stores in the instance or the
//! container it is handed.

mod common;

use common::Project;
use serde_json::Value;

/// `(line, qualname, target)` of every `MUT201` report in `path`.
fn reported(p: &Project, path: &str) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .filter(|d| d["path"] == path && d["rule_code"] == "MUT201")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn r(line: u64, qualname: &str, target: &str) -> (u64, String, String) {
    (line, qualname.to_owned(), target.to_owned())
}

fn project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"MUT201\"]\n\n{contracts}"
        ),
    )
    .write("pkg/__init__.py", "");
    p
}

const LOOPS: &str = r#"class Rows(list[list[int]]):
    pass


class Own(list[list[int]]):
    def __iter__(self):
        return iter([])


class Table:
    def __init__(self) -> None:
        self.rows: list[dict[str, int]] = []
        self.cells: dict[str, list[int]] = {}
        self.fixed: tuple[list[int], ...] = ()
        self.maybe: list[list[int]] | None = None
        self.grid: list[list[list[int]]] = []


def bump(rows: Rows) -> None:
    for row in rows:
        row.append(1)


def reset(table: Table) -> None:
    for row in table.rows:
        row["n"] = 0


def reset_first(table: Table) -> None:
    for row in table.rows[0:1]:
        row["n"] = 0


def copied(table: Table) -> None:
    for row in list(table.rows):
        row["n"] = 0


def counted(table: Table) -> None:
    for i, row in enumerate(table.rows):
        row["n"] = i


def backwards(table: Table) -> None:
    for row in reversed(table.rows):
        row["n"] = 0


def ordered(table: Table) -> None:
    for row in sorted(table.rows, key=len):
        row["n"] = 0


def comprehension(table: Table) -> None:
    [row.clear() for row in table.rows]


def fixed(table: Table) -> None:
    for cell in table.fixed:
        cell.append(1)


def maybe(table: Table) -> None:
    if table.maybe is not None:
        for cell in table.maybe:
            cell.append(1)


def nested(table: Table) -> None:
    for row in table.grid:
        for cell in row:
            cell.append(1)


def values_copied(table: Table) -> None:
    for cell in list(table.cells.values()):
        cell.append(1)


def items_sorted(table: Table) -> None:
    for _, cell in sorted(table.cells.items()):
        cell.append(1)


def rows_copied(rows: Rows) -> None:
    for row in rows.copy():
        row.append(1)


def first_of_copy(table: Table) -> None:
    list(table.rows)[0]["n"] = 1


def keys(table: Table) -> None:
    for key in table.cells:
        print(key.upper())


def sorted_keys(table: Table) -> None:
    for key in sorted(table.cells):
        print(key.upper())


def own_iteration(rows: Own) -> None:
    for row in rows:
        row.append(1)


def only_read(table: Table) -> int:
    total = 0
    for row in table.rows:
        total += len(row)
    return total
"#;

/// A step of a loop over a sequence container is an entry of it, as one over `values()` is:
/// also over a slice, a copy, `enumerate`, `reversed`, `sorted`, in a comprehension, over a
/// tuple, an optional list, and an entry that is a list itself. A loop over a mapping (or the
/// sorted keys of one) steps over keys, a list subclass with its own `__iter__` hands out what
/// that method does, and a loop that only reads changes nothing.
#[test]
fn loops_over_a_sequence_step_to_its_entries() {
    let contract = "[[tool.heki.write-owners]]\nname = \"rows\"\n\
         targets = [\"pkg.m.Rows[*]\", \"pkg.m.Own[*]\", \"pkg.m.Table.*\"]\n\
         allowed-writers = []\n";
    let p = project("item_entry_loops", contract);
    p.write("pkg/m.py", LOOPS);
    let (rows, table) = ("pkg.m.Rows[*]", "pkg.m.Table.*");
    assert_eq!(
        reported(&p, "pkg/m.py"),
        vec![
            r(21, "bump", rows),
            r(26, "reset", table),
            r(31, "reset_first", table),
            r(36, "copied", table),
            r(41, "counted", table),
            r(46, "backwards", table),
            r(51, "ordered", table),
            r(55, "comprehension", table),
            r(60, "fixed", table),
            r(66, "maybe", table),
            r(72, "nested", table),
            r(77, "values_copied", table),
            r(82, "items_sorted", table),
            r(87, "rows_copied", rows),
            r(91, "first_of_copy", table),
        ]
    );
}

const NARROWED: &str = r#"from collections import defaultdict


class Imports(defaultdict[str, set[str]]):
    pass


def log() -> None:
    pass


def then_more(x: object, flag: bool) -> None:
    if isinstance(x, Imports):
        x["typing"].add("a")
    if flag:
        log()


def with_else(x: object) -> None:
    if isinstance(x, Imports):
        names = x["typing"]
        names.add("a")
    else:
        log()


def returned_early(x: object) -> None:
    if not isinstance(x, Imports):
        return
    x["typing"].add("a")


def looped(x: object) -> None:
    if isinstance(x, Imports):
        for names in x.values():
            names.add("a")
    log()


def untested(x: object) -> None:
    x["typing"].add("a")
"#;

/// An item read under an `isinstance` test of the value is one of the narrowed class's items,
/// whatever the rest of the function: the class comes from the read's own block. A value of
/// unknown class writes no item of the class.
#[test]
fn an_item_read_under_a_narrowing_is_an_entry_of_the_narrowed_class() {
    let contract = "[[tool.heki.write-owners]]\nname = \"typing\"\n\
         targets = ['pkg.n.Imports[\"typing\"]', \"pkg.n.Imports[*]\"]\nallowed-writers = []\n";
    let p = project("item_entry_narrowed", contract);
    p.write("pkg/n.py", NARROWED);
    let (typing, all) = ("pkg.n.Imports[\"typing\"]", "pkg.n.Imports[*]");
    assert_eq!(
        reported(&p, "pkg/n.py"),
        vec![
            r(14, "then_more", typing),
            r(22, "with_else", typing),
            r(30, "returned_early", typing),
            r(36, "looped", all),
        ]
    );
}

const KINDS: &str = r#"from collections import defaultdict


class Imports(defaultdict[str, set[str]]):
    pass


class Model:
    def __init__(self) -> None:
        self.cells: dict[str, int] = {}
"#;

const HELPERS: &str = r#"def fill(target) -> None:
    target["typing"] = set()


def fill_two(target) -> None:
    target["typing"] = set()
    target.pop("os")


def fill_and_clear(target) -> None:
    target["typing"] = set()
    target.clear()


def forward(target) -> None:
    fill(target)


def computed(target, name: str) -> None:
    target[name.lower()] = set()
"#;

const CALLERS: &str = r#"from pkg.helpers import computed, fill, fill_and_clear, fill_two, forward
from pkg.kinds import Imports, Model


def hand(imports: Imports) -> None:
    fill(imports)


def hand_two(imports: Imports) -> None:
    fill_two(imports)


def hand_and_clear(imports: Imports) -> None:
    fill_and_clear(imports)


def hand_on(imports: Imports) -> None:
    forward(imports)


def hand_field(model: Model) -> None:
    fill(model.cells)


def hand_computed(imports: Imports) -> None:
    computed(imports, "x")
"#;

/// A helper in another module storing or removing the item of a constant key in the instance
/// or the container it is handed writes that entry, as a store of the caller's own does, also
/// through a second helper; one changing it otherwise also writes the instance as a whole. A
/// key the helper computes names no single entry, and a key it does not store is not written.
#[test]
fn the_constant_keys_a_helper_stores_are_the_entries_the_caller_writes() {
    let contract = "[[tool.heki.write-owners]]\nname = \"typing\"\n\
         targets = ['pkg.kinds.Imports[\"typing\"]', 'pkg.kinds.Model.cells[\"typing\"]']\n\
         allowed-writers = []\n\n\
         [[tool.heki.write-owners]]\nname = \"os\"\n\
         targets = ['pkg.kinds.Imports[\"os\"]']\nallowed-writers = []\n\n\
         [[tool.heki.write-owners]]\nname = \"all\"\n\
         targets = [\"pkg.kinds.Imports[*]\"]\nallowed-writers = []\n";
    let p = project("item_entry_helper_keys", contract);
    p.write("pkg/kinds.py", KINDS)
        .write("pkg/helpers.py", HELPERS)
        .write("pkg/callers.py", CALLERS);
    let (typing, os, all) = (
        "pkg.kinds.Imports[\"typing\"]",
        "pkg.kinds.Imports[\"os\"]",
        "pkg.kinds.Imports[*]",
    );
    // A write of one entry that `typing` and `all` both report is one report, standing for both.
    assert_eq!(
        reported(&p, "pkg/callers.py"),
        vec![
            r(6, "hand", typing),
            r(10, "hand_two", os),
            r(10, "hand_two", typing),
            r(10, "hand_two", all),
            r(14, "hand_and_clear", typing),
            r(14, "hand_and_clear", all),
            r(18, "hand_on", typing),
            r(22, "hand_field", "pkg.kinds.Model.cells[\"typing\"]"),
            r(26, "hand_computed", all),
        ]
    );
    // The two entries `fill_two` changes are two accesses at its call: an entry each, whichever
    // contracts report them.
    let (code, _, stderr) = p.heki(&["check", "--baseline", "base.toml", "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    let entries: Vec<&str> = (written.lines())
        .filter(|line| line.contains("qualname = \"hand_two\""))
        .collect();
    assert_eq!(entries.len(), 2, "{written}");
    for (entry, key) in entries.iter().zip(["os", "typing"]) {
        let target = format!("target = \"pkg.kinds.Imports[\\\"{key}\\\"]\", heuristic = 1,");
        assert!(entry.contains(&target), "{written}");
    }
}
