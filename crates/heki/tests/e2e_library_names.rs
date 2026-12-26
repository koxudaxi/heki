//! The names an import gives a library class, end to end through the real binary: a class has
//! the effects and the types the catalog lists for it under each of its public names, as the
//! annotation of a parameter, an attribute or a result and in an `isinstance` test alike.

mod common;

use common::Project;
use serde_json::Value;

/// `line rule target [certainty]` of every report of `EFF101` and `EFF103` for `app.py`.
fn found(name: &str, files: &[(&str, &str)], app: &str) -> Vec<String> {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    p.write("app.py", app);
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101,EFF103"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    (reports.iter())
        .map(|r| {
            let text = |key: &str| r[key].as_str().unwrap();
            format!(
                "{} {} {} [{}]",
                r["line"],
                text("rule_code"),
                text("target"),
                text("certainty")
            )
        })
        .collect()
}

const MODELS: &str = r#"from django.db import models


class Order(models.Model):
    pass
"#;

/// `NAME` stands for the class as the import line `IMPORT` binds it.
const QUERY_SET: &str = r#"IMPORT

from models import Order


class Report:
    def __init__(self, rows: NAME[Order]) -> None:
        self.rows = rows


def loaded() -> NAME[Order]: ...


async def of_parameter(rows: NAME[Order]) -> int:
    return rows.count()


async def of_attribute(report: Report) -> int:
    return report.rows.count()


async def of_result() -> int:
    return loaded().count()


async def of_test(rows: object) -> int:
    if isinstance(rows, NAME):
        return rows.count()
    return 0


async def of_a_second_test(rows: NAME[Order] | None) -> int:
    if isinstance(rows, NAME):
        return rows.count()
    return 0


def in_a_loop(rows: NAME[Order], ids: list[int]) -> None:
    for i in ids:
        rows.filter(pk=i).exists()


def builds(rows: NAME[Order], ids: list[int]) -> None:
    for i in ids:
        rows.filter(pk=i)
"#;

fn query_set(name: &str, import: &str, class: &str, models: &str) -> Vec<String> {
    let app = QUERY_SET.replace("IMPORT", import).replace("NAME", class);
    found(name, &[("models.py", models)], &app)
}

/// `QuerySet` has the same reports by its public name, through the package, and by the name of
/// the module defining it, which the catalog lists it by. A call that only builds a query has
/// none.
#[test]
fn a_query_set_is_one_class_under_each_of_its_names() {
    let count = "django.db.models.query.QuerySet.count";
    let expected = vec![
        format!("15 EFF101 {count} [heuristic]"),
        format!("19 EFF101 {count} [heuristic]"),
        format!("23 EFF101 {count} [heuristic]"),
        format!("28 EFF101 {count} [heuristic]"),
        format!("34 EFF101 {count} [heuristic]"),
        "40 EFF103 django.db.models.query.QuerySet.exists [heuristic]".to_owned(),
    ];
    for (name, import, class) in [
        (
            "names_defining",
            "from django.db.models.query import QuerySet",
            "QuerySet",
        ),
        (
            "names_public",
            "from django.db.models import QuerySet",
            "QuerySet",
        ),
        (
            "names_package",
            "from django.db import models",
            "models.QuerySet",
        ),
    ] {
        assert_eq!(query_set(name, import, class, MODELS), expected, "{name}");
    }
}

const GET: &str = r#"from django.db.models import QuerySet

from models import Order


async def one(rows: QuerySet[Order]) -> Order:
    return rows.get(pk=1)
"#;

/// A project class deriving from `QuerySet` that replaces what `get` runs opens the claim for a
/// value annotated by the public name too: the value may be an instance of it.
#[test]
fn a_subclass_opens_the_claim_of_the_public_name() {
    let get = "7 EFF101 django.db.models.query.QuerySet.get";
    assert_eq!(
        found("names_plain", &[("models.py", MODELS)], GET),
        [format!("{get} [exact]")]
    );
    let replacing = format!(
        "{MODELS}\n\nclass Cached(models.QuerySet):\n    def _fetch_all(self):\n        return None\n"
    );
    assert_eq!(
        found("names_replaced", &[("models.py", &replacing)], GET),
        [format!("{get} [heuristic]")]
    );
}

/// The other classes the catalog lists with a second name, and a project's own class of such a
/// name, which is the project's.
#[test]
fn a_manager_has_its_effects_by_the_name_of_its_module() {
    let app = |import: &str| {
        format!("{import}\n\n\nasync def total(rows: Manager) -> int:\n    return rows.count()\n")
    };
    let expected = ["5 EFF101 django.db.models.Manager.count [exact]"];
    for (name, import) in [
        ("names_manager", "from django.db.models import Manager"),
        (
            "names_manager_module",
            "from django.db.models.manager import Manager",
        ),
    ] {
        assert_eq!(found(name, &[], &app(import)), expected, "{name}");
    }
    let own = [
        ("django/__init__.py", ""),
        ("django/db/__init__.py", ""),
        ("django/db/models/__init__.py", ""),
        (
            "django/db/models/manager.py",
            "class Manager:\n    def count(self) -> int:\n        return 0\n",
        ),
    ];
    assert_eq!(
        found(
            "names_own_manager",
            &own,
            &app("from django.db.models.manager import Manager")
        ),
        Vec::<String>::new()
    );
}

/// A class a library gives several names has its requests and queries under each of them.
#[test]
fn a_client_has_its_effects_under_each_of_its_names() {
    let calls = |name: &str, import: &str, class: &str, call: &str| -> Vec<String> {
        let app =
            format!("{import}\n\n\nasync def run(client: {class}) -> None:\n    client.{call}\n");
        found(name, &[], &app)
    };
    for (name, target, call, imports) in [
        (
            "names_requests",
            "requests.Session.get",
            "get(\"https://example.com\")",
            &[
                ("import requests", "requests.Session"),
                ("from requests.sessions import Session", "Session"),
            ][..],
        ),
        (
            "names_connection",
            "sqlalchemy.engine.Connection.execute",
            "execute(\"select 1\")",
            &[
                ("from sqlalchemy.engine import Connection", "Connection"),
                ("from sqlalchemy import Connection", "Connection"),
                ("import sqlalchemy", "sqlalchemy.Connection"),
            ],
        ),
        (
            "names_redis",
            "redis.Redis.get",
            "get(\"key\")",
            &[
                ("import redis", "redis.Redis"),
                ("from redis.client import Redis", "Redis"),
            ],
        ),
    ] {
        for (i, (import, class)) in imports.iter().enumerate() {
            let reports = calls(&format!("{name}_{i}"), import, class, call);
            assert_eq!(reports.len(), 1, "{import}: {reports:?}");
            assert!(
                reports[0].starts_with(&format!("5 EFF101 {target} ")),
                "{import}: {reports:?}"
            );
        }
    }
}

/// A class read by one of its other names makes the same objects and has the same methods.
#[test]
fn a_class_object_is_one_under_each_of_its_names() {
    let app = r#"from django.db.models import QuerySet
from requests.sessions import Session


async def of_a_new_one() -> None:
    with Session() as session:
        session.get("https://example.com")


async def of_the_class(rows) -> int:
    return QuerySet.count(rows)
"#;
    assert_eq!(
        found("names_class_object", &[], app),
        [
            "7 EFF101 requests.Session.get [exact]",
            "11 EFF101 django.db.models.query.QuerySet.count [heuristic]",
        ]
    );
}
