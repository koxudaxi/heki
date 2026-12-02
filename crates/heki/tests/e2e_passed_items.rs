//! A loop over what a project function returns of the argument it is passed (`for i in
//! unique(ids)`) steps through that argument's items: `EFF103` names the argument's origin, in
//! the same module and through another one, and every other value reaching the parameter, or a
//! callee that may return something else, leaves the report heuristic.

mod common;

use common::Project;
use serde_json::Value;

const HELPERS: &str = r#"def ordered(xs):
    if not xs:
        return []
    return sorted(set(xs))


def counted(xs):
    return [str(x) for x in xs]


def lines(text):
    return text.splitlines()


def constant(xs):
    xs = [1, 2]
    return xs


def defaulted(xs=(1, 2)):
    return list(xs)


def second(xs, ys):
    return list(ys)


def grown(xs):
    ys = list(xs)
    ys.append(0)
    return ys


def spread(*xs):
    return list(xs)


def chosen(xs, flag):
    if flag:
        return list(xs)
    return [1, 2]
"#;

const MAIN: &str = r#"import sqlite3

from app.helpers import chosen, constant, counted, defaulted, grown, lines, ordered, second, spread

Q = "SELECT 1 WHERE ? = ?"


def keep(xs):
    return [x for x in xs if x]


def same(xs):
    return list(xs)


class Picker:
    def pick(self, xs):
        return list(xs)

    @staticmethod
    def fixed(xs):
        return tuple(xs)


class Other(Picker):
    def pick(self, xs):
        return [1, 2]


class Plain:
    def pick(self, xs):
        return list(xs)


def positives(conn: sqlite3.Connection, ids, text, plain: Plain):
    for i in ordered(ids):
        conn.execute(Q, (i, 1))
    for i in counted(ids):
        conn.execute(Q, (i, 2))
    for i in keep(ordered(ids)):
        conn.execute(Q, (i, 3))
    for i in plain.pick(ids):
        conn.execute(Q, (i, 4))
    for i in Picker.fixed(xs=ids):
        conn.execute(Q, (i, 5))
    # Pieces of a parameter's text are not followed, as in a loop over `text.splitlines()`.
    for line in lines(text):
        conn.execute(Q, (line, 6))
    for i in same(same(same(same(ids)))):
        conn.execute(Q, (i, 7))


def negatives(conn: sqlite3.Connection, ids, picker: Picker, flag, n):
    for i in constant(ids):
        conn.execute(Q, (i, 11))
    for i in defaulted():
        conn.execute(Q, (i, 12))
    for i in second(ids, (1, 2)):
        conn.execute(Q, (i, 13))
    for i in second(ys=(1, 2), xs=ids):
        conn.execute(Q, (i, 14))
    for i in picker.pick(ids):
        conn.execute(Q, (i, 15))
    for i in ordered(ids)[0]:
        conn.execute(Q, (i, 16))
    for i in grown(ids):
        conn.execute(Q, (i, 17))
    for i in spread(*ids):
        conn.execute(Q, (i, 18))
    for i in ordered(*ids):
        conn.execute(Q, (i, 19))
    for i in chosen(ids, flag):
        conn.execute(Q, (i, 20))
    for i in same(same(same(same(same(ids))))):
        conn.execute(Q, (i, 21))
    for i in [str(x) for x in keep(ids)]:
        conn.execute(Q, (i, 22))
    xs = ids
    while n:
        xs = keep(xs)
        n -= 1
    for i in xs:
        conn.execute(Q, (i, 23))
"#;

/// `(line, certainty, message)` of every `EFF103` report.
fn eff103(p: &Project) -> Vec<(u64, String, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF103")
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["certainty"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn exact(line: u64, message: &str) -> (u64, String, String) {
    (line, "exact".to_owned(), message.to_owned())
}

#[test]
fn a_loop_over_what_a_function_returns_of_its_argument_steps_through_the_argument() {
    let p = Project::new("passed_items");
    p.write("app/__init__.py", "")
        .write("app/helpers.py", HELPERS)
        .write("app/main.py", MAIN);
    let found = eff103(&p);
    let statement = "sends a database statement: `sqlite3.Connection.execute`";
    let over = |name: &str| format!("every iteration over parameter `{name}` {statement}");
    assert_eq!(
        found
            .iter()
            .filter(|r| r.1 == "exact")
            .cloned()
            .collect::<Vec<_>>(),
        vec![
            exact(37, &over("ids")),
            exact(
                39,
                &format!("every iteration, once for each item of parameter `ids`, {statement}")
            ),
            exact(41, &over("ids")),
            exact(43, &over("ids")),
            exact(45, &over("ids")),
            exact(50, &over("ids")),
        ]
    );
    // Each wrong-fact shape is still reported, as a heuristic report.
    let heuristic: Vec<u64> = (found.iter())
        .filter(|r| r.1 != "exact")
        .map(|r| r.0)
        .collect();
    assert_eq!(
        heuristic,
        vec![48, 55, 57, 59, 61, 63, 65, 67, 69, 71, 73, 75, 77, 83]
    );
}

/// The callee in another module changes from returning its argument's items to returning a
/// constant: the caller's report follows the callee's text.
#[test]
fn a_change_of_the_callee_in_another_module_changes_the_report() {
    let p = Project::new("passed_items_edit");
    p.write("app/__init__.py", "")
        .write(
            "app/helpers.py",
            "def ordered(xs):\n    return sorted(xs)\n",
        )
        .write(
            "app/main.py",
            "import sqlite3\n\nfrom app.helpers import ordered\n\n\n\
             def run(conn: sqlite3.Connection, ids):\n    for i in ordered(ids):\n        \
             conn.execute(\"SELECT ?\", (i,))\n",
        );
    let tiers = |p: &Project| -> Vec<String> { eff103(p).into_iter().map(|r| r.1).collect() };
    assert_eq!(tiers(&p), vec!["exact"]);
    p.write("app/helpers.py", "def ordered(xs):\n    return [1, 2]\n");
    assert_eq!(tiers(&p), vec!["heuristic"]);
}

/// A callee that replaces or adds items of its parameter before returning it hands on none of
/// the argument's own items: the report stays heuristic.
#[test]
fn a_callee_changing_its_parameter_gives_no_exact_origin() {
    let p = Project::new("passed_items_mutated");
    p.write(
        "app.py",
        "import sqlite3\n\n\n\
         def replaced(xs):\n    xs[:] = [1, 2]\n    return list(xs)\n\n\n\
         def emptied(xs):\n    xs.clear()\n    xs.append(1)\n    return list(xs)\n\n\n\
         def run(conn: sqlite3.Connection, ids):\n    \
         for i in replaced(ids):\n        conn.execute(\"SELECT ?\", (i,))\n    \
         for i in emptied(ids):\n        conn.execute(\"SELECT ?\", (i,))\n",
    );
    let tiers: Vec<String> = eff103(&p).into_iter().map(|r| r.1).collect();
    assert_eq!(tiers, vec!["heuristic", "heuristic"]);
}

/// A function whose every return is a filtered comprehension over its parameter hands on the
/// argument's own items, so the loop over its result is over the caller's data.
#[test]
fn a_comprehension_over_the_parameter_gives_an_exact_origin() {
    let p = Project::new("passed_items_filtered");
    p.write(
        "app.py",
        "import sqlite3\n\n\n\
         def load(items):\n    return [i for i in items if i]\n\n\n\
         def process(conn: sqlite3.Connection, items: list[str]):\n    \
         for x in load(items):\n        conn.execute(\"SELECT ?\", (x,))\n",
    );
    let tiers: Vec<String> = eff103(&p).into_iter().map(|r| r.1).collect();
    assert_eq!(tiers, vec!["exact"]);
}

/// Overriding methods that each hand on the items of a different parameter, and an argument
/// whose origin cannot be followed, give no exact origin.
#[test]
fn callees_disagreeing_on_the_parameter_or_an_open_argument_give_no_exact_origin() {
    let p = Project::new("passed_items_disagree");
    p.write(
        "app.py",
        "import sqlite3\n\nfrom elsewhere import fetch\n\n\n\
         class Left:\n    def pick(self, xs, ys):\n        return list(xs)\n\n\n\
         class Right(Left):\n    def pick(self, xs, ys):\n        return [str(y) for y in ys]\n\n\n\
         def same(xs):\n    return list(xs)\n\n\n\
         def run(conn: sqlite3.Connection, ids, side: Left):\n    \
         for i in side.pick(ids, ids):\n        conn.execute(\"SELECT ?\", (i,))\n    \
         for i in same(fetch()):\n        conn.execute(\"SELECT ?\", (i,))\n    \
         grown = [1]\n    grown.append(ids)\n    \
         for i in same(grown):\n        conn.execute(\"SELECT ?\", (i,))\n",
    );
    let tiers: Vec<String> = eff103(&p).into_iter().map(|r| r.1).collect();
    assert_eq!(tiers, vec!["heuristic", "heuristic", "heuristic"]);
}
