//! `call-owners` on a method of a library class, end to end through the real binary: an object in
//! a state the catalog knows (`sqlite3.connect(":memory:")`, `sqlite3.connect("shop.db")`, an
//! `httpx.Client` on a local transport) is an instance of the library class for every contract
//! that names calls outside the project.

mod common;

use common::Project;

/// `line code message` of every report of `text` as `shop/views.py` under `config`, without the
/// chain and the help.
fn reports(name: &str, config: &str, text: &str) -> Vec<String> {
    let p = Project::new(name);
    p.write("heki.toml", config)
        .write("shop/__init__.py", "")
        .write("shop/views.py", text);
    let (_, stdout, stderr) = p.check(&["--output-format", "json"]);
    let diagnostics: Vec<serde_json::Value> =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("{e}: {stdout}{stderr}"));
    (diagnostics.iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let line = d["line"].as_u64().unwrap();
            format!("{line} {} {message}", d["rule_code"].as_str().unwrap())
        })
        .collect()
}

const VIEWS: &str = r#"import sqlite3


def memory() -> None:
    conn = sqlite3.connect(":memory:")
    conn.commit()


def on_file() -> None:
    conn = sqlite3.connect("shop.db")
    conn.commit()


def by_param(path: str) -> None:
    conn = sqlite3.connect(path)
    conn.commit()


def opened():
    return sqlite3.connect(":memory:")


def through_helper() -> None:
    opened().commit()


def through_cursor() -> None:
    cursor = sqlite3.connect(":memory:").cursor()
    cursor.connection.commit()


class Repo:
    def __init__(self) -> None:
        self.conn = sqlite3.connect("shop.db")

    def save(self) -> None:
        self.conn.commit()


def commit() -> None:
    sqlite3.connect(":memory:").commit()
"#;

#[test]
fn a_library_object_in_a_known_state_is_its_library_class() {
    let config = |target: &str| {
        format!(
            "[[call-owners]]\nname = \"commit\"\ntargets = [\"{target}\"]\nallowed-callers = [\"shop.views.commit\"]\n"
        )
    };
    let called = |line: u32, caller: &str| {
        format!(
            "{line} MUT204 `{caller}` calls `sqlite3.Connection.commit` outside the call owners of `commit`"
        )
    };
    assert_eq!(
        reports(
            "library_state_commit",
            &config("sqlite3.Connection.commit"),
            VIEWS
        ),
        [
            called(6, "memory"),
            called(11, "on_file"),
            called(16, "by_param"),
            called(24, "through_helper"),
            called(29, "through_cursor"),
            called(37, "Repo.save"),
        ]
    );
    // The method of another class of the library is no target.
    assert_eq!(
        reports(
            "library_state_execute",
            &config("sqlite3.Cursor.fetchone"),
            VIEWS
        ),
        Vec::<String>::new()
    );
}

/// The other contracts that name a call outside the project read the same name: an effect
/// boundary, an invalidator, and a producer of a shared result.
#[test]
fn every_contract_names_a_library_object_in_a_known_state_by_its_class() {
    let boundary = r#"[[effect-boundaries]]
name = "views"
scopes = ["shop.views.*"]
forbid-calls = ["sqlite3.Connection.commit"]
"#;
    assert_eq!(
        reports("library_state_boundary", boundary, VIEWS).len(),
        7,
        "{:#?}",
        reports("library_state_boundary", boundary, VIEWS)
    );

    let invalidation = r#"[[invalidation]]
name = "total"
targets = ["shop.views.Order.total"]
invalidators = ["sqlite3.Connection.commit"]
"#;
    let orders = r#"import sqlite3


class Order:
    def __init__(self) -> None:
        self.total = 0


def announced(order: Order) -> None:
    conn = sqlite3.connect(":memory:")
    order.total = 1
    conn.commit()


def silent(order: Order) -> None:
    conn = sqlite3.connect(":memory:")
    order.total = 1
    conn.rollback()
"#;
    let found = reports("library_state_invalidation", invalidation, orders);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].starts_with("17 MUT208 `silent`"), "{found:#?}");

    let producer = r#"[[readonly-returns]]
name = "rows"
producers = ["sqlite3.Cursor.fetchall"]
"#;
    let rows = r#"import sqlite3


def rows() -> None:
    found = sqlite3.connect(":memory:").execute("SELECT 1").fetchall()
    found.append((2,))


def load() -> list[tuple[int]]:
    return sqlite3.connect(":memory:").execute("SELECT 1").fetchall()


def loaded() -> None:
    found = load()
    found.append((2,))
"#;
    let found = reports("library_state_producer", producer, rows);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert!(found[0].starts_with("6 MUT202 `rows`"), "{found:#?}");
    assert!(found[1].starts_with("15 MUT202 `loaded`"), "{found:#?}");
}
