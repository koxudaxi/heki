//! The names an import gives a library class, end to end through the real binary: a class has
//! the effects and the types the catalog lists for it under each of its public names, as the
//! annotation of a parameter, an attribute or a result and in an `isinstance` test alike. A
//! report and a contract read the name as the code writes it.

mod common;

use common::Project;
use serde_json::Value;

/// `line rule target [certainty]` of every report of `EFF101`, `EFF102`, `EFF103` and `EFF201`
/// for `app.py`.
fn found(name: &str, files: &[(&str, &str)], app: &str) -> Vec<String> {
    let p = Project::new(name);
    for (path, text) in files {
        p.write(path, text);
    }
    p.write("app.py", app);
    let (code, stdout, stderr) = p.check(&[
        "--output-format",
        "json",
        "--select",
        "EFF101,EFF102,EFF103,EFF201",
    ]);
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
    for (name, import, class, written) in [
        (
            "names_defining",
            "from django.db.models.query import QuerySet",
            "QuerySet",
            "django.db.models.query.QuerySet",
        ),
        (
            "names_public",
            "from django.db.models import QuerySet",
            "QuerySet",
            "django.db.models.QuerySet",
        ),
        (
            "names_package",
            "from django.db import models",
            "models.QuerySet",
            "django.db.models.QuerySet",
        ),
    ] {
        let mut expected: Vec<String> = [15, 19, 23, 28, 34]
            .map(|line| format!("{line} EFF101 {written}.count [heuristic]"))
            .into();
        // `filter` gives an object of the class the row names.
        expected.push("40 EFF103 django.db.models.query.QuerySet.exists [heuristic]".to_owned());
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
    let get = "7 EFF101 django.db.models.QuerySet.get";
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
    for (name, import) in [
        ("names_manager", "from django.db.models import Manager"),
        (
            "names_manager_module",
            "from django.db.models.manager import Manager",
        ),
    ] {
        let module = import.split(' ').nth(1).unwrap();
        let expected = [format!("5 EFF101 {module}.Manager.count [exact]")];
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
    for (name, call, names) in [
        (
            "names_requests",
            "get(\"https://example.com\")",
            &["requests.Session", "requests.sessions.Session"][..],
        ),
        (
            "names_connection",
            "execute(\"select 1\")",
            &[
                "sqlalchemy.engine.Connection",
                "sqlalchemy.Connection",
                "sqlalchemy.engine.base.Connection",
            ],
        ),
        (
            "names_redis",
            "get(\"key\")",
            &["redis.Redis", "redis.client.Redis"],
        ),
    ] {
        for (i, class) in names.iter().enumerate() {
            let (module, _) = class.rsplit_once('.').unwrap();
            let app = format!(
                "import {module}\n\n\nasync def run(client: {class}) -> None:\n    client.{call}\n"
            );
            let reports = found(&format!("{name}_{i}"), &[], &app);
            let method = call.split('(').next().unwrap();
            assert_eq!(reports.len(), 1, "{class}: {reports:?}");
            assert!(
                reports[0].starts_with(&format!("5 EFF101 {class}.{method} ")),
                "{class}: {reports:?}"
            );
        }
    }
}

/// A class read by one of its other names makes the same objects and has the same methods, by the
/// name an import binds and through the module object alike.
#[test]
fn a_class_object_is_one_under_each_of_its_names() {
    let app = r#"import requests.sessions
from django.db.models import QuerySet
from requests.sessions import Session


async def of_a_new_one() -> None:
    with Session() as session:
        session.get("https://example.com")


async def of_the_class(rows) -> int:
    return QuerySet.count(rows)


def made_by_name(urls: list[str]) -> None:
    for url in urls:
        Session()


def made_through_the_module(urls: list[str]) -> None:
    for url in urls:
        requests.sessions.Session()
"#;
    assert_eq!(
        found("names_class_object", &[], app),
        [
            "8 EFF101 requests.sessions.Session.get [exact]",
            "12 EFF101 django.db.models.QuerySet.count [heuristic]",
            "17 EFF102 requests.sessions.Session [exact]",
            "22 EFF102 requests.sessions.Session [exact]",
        ]
    );
}

/// The annotation of a local variable names the class as that of a parameter does, also beside a
/// value that has the class under the name the catalog lists.
#[test]
fn a_local_annotation_by_the_public_name_keeps_the_claim() {
    let app = r#"from django.db import models

from models import Order


async def of_a_query() -> Order:
    rows: models.QuerySet[Order] = Order.objects.all()
    return rows.filter(pk=1).get()


async def of_an_object(raw: object) -> object:
    rows: models.QuerySet = raw
    return rows.get()
"#;
    assert_eq!(
        found("names_local", &[("models.py", MODELS)], app),
        [
            "8 EFF101 django.db.models.query.QuerySet.get [exact]",
            "13 EFF101 django.db.models.QuerySet.get [exact]",
        ]
    );
}

const SESSIONS: &str = r#"import requests.sessions


class Client(requests.sessions.Session):
    pass


async def of_a_subclass(client: Client) -> None:
    client.get("https://example.com")


async def of_the_class(client: requests.sessions.Session) -> None:
    client.get("https://example.com")
"#;

/// A class of a project module that has the name of a library's is the project's, for the classes
/// deriving from it too.
#[test]
fn a_project_class_of_a_library_name_takes_no_row_of_the_library() {
    assert_eq!(
        found("names_library_base", &[], SESSIONS),
        [
            "9 EFF101 requests.Session.get [exact]",
            "13 EFF101 requests.sessions.Session.get [exact]",
        ]
    );
    let own = [
        ("requests/__init__.py", ""),
        (
            "requests/sessions.py",
            "class Session:\n    def get(self, url):\n        return url\n",
        ),
    ];
    assert_eq!(
        found("names_own_base", &own, SESSIONS),
        Vec::<String>::new()
    );
}

/// An entry of the configuration written under a name of the class describes the calls by that
/// name, before the row of the catalog.
#[test]
fn an_entry_written_under_a_public_name_answers_first() {
    let app = r#"import requests


async def excluded(client: requests.sessions.Session) -> None:
    client.get("https://example.com")


async def added(client: requests.sessions.Session) -> None:
    client.close()


async def by_the_row(client: requests.sessions.Session) -> None:
    client.post("https://example.com")


async def by_the_listed_name(client: requests.Session) -> None:
    client.get("https://example.com")
    client.close()
"#;
    let entries = r#"[[ecosystem]]
symbol = "requests.sessions.Session.get"
effects = []

[[ecosystem]]
symbol = "requests.sessions.Session.close"
effects = ["blocking_net"]
"#;
    assert_eq!(
        found("names_entries", &[("heki.toml", entries)], app),
        [
            "9 EFF101 requests.sessions.Session.close [exact]",
            "13 EFF101 requests.sessions.Session.post [exact]",
            "17 EFF101 requests.Session.get [exact]",
        ]
    );
}

/// The method of a library class called through the class object runs what a subclass replaces on
/// the instance it is handed, however the call hands it: by keyword, as one of two classes, or
/// from a value heki does not know. Without such a subclass the row describes the call.
#[test]
fn an_instance_handed_to_the_method_of_the_class_object_may_replace_what_it_runs() {
    let app = r#"import requests

from clients import Cached, Other


async def by_keyword(url: str) -> None:
    requests.Session.get(self=Cached(), url=url)


async def of_two(session: Cached | Other, url: str) -> None:
    requests.Session.get(session, url)


async def of_an_unknown_one(session, url: str) -> None:
    requests.Session.get(session, url)


async def of_the_other_name(session: requests.sessions.Session, url: str) -> None:
    session.get(url)
"#;
    for (name, body, certainty) in [
        (
            "names_replacing",
            "    def request(self, method, url, **kwargs):\n        return None\n",
            "heuristic",
        ),
        ("names_deriving", "    pass\n", "exact"),
    ] {
        let clients = format!(
            "import requests\n\n\nclass Cached(requests.Session):\n{body}\n\nclass Other(requests.Session):\n{body}"
        );
        assert_eq!(
            found(name, &[("clients.py", &clients)], app),
            [
                format!("7 EFF101 requests.Session.get [{certainty}]"),
                format!("11 EFF101 requests.Session.get [{certainty}]"),
                format!("15 EFF101 requests.Session.get [{certainty}]"),
                format!("19 EFF101 requests.sessions.Session.get [{certainty}]"),
            ],
            "{name}"
        );
    }
}

/// A glob of a contract is matched to the name the code writes, and a class written out names the
/// class under each of its names.
#[test]
fn a_contract_reads_the_name_as_written() {
    let app = "from requests.sessions import Session\n\n\ndef run(session: Session) -> None:\n    session.get(\"https://example.com\")\n";
    for (name, entry, matches) in [
        ("names_glob", "requests.sessions.Se*.get", true),
        ("names_other_glob", "requests.Se*.get", false),
        ("names_literal", "requests.Session.get", true),
    ] {
        let contract = format!(
            "[[effect-boundaries]]\nname = \"no-calls\"\nscopes = [\"app\"]\nforbid-calls = [\"{entry}\"]\n"
        );
        let reports = found(name, &[("heki.toml", &contract)], app);
        assert_eq!(!reports.is_empty(), matches, "{entry}: {reports:?}");
    }
}

/// What the constructor of a class does is known only from a row of the constructor: the other
/// names of the class say nothing about it.
#[test]
fn a_constructor_without_a_row_is_not_pure() {
    let app = "import sqlalchemy\nfrom sqlalchemy.engine import Connection\n\n\ndef listed(engine):\n    return Connection(engine)\n\n\ndef public(engine):\n    return sqlalchemy.Connection(engine)\n";
    let contract =
        "[[effect-boundaries]]\nname = \"core\"\nscopes = [\"app\"]\nforbid = [\"pure\"]\n";
    let reports = found("names_constructor", &[("heki.toml", contract)], app);
    assert_eq!(reports.len(), 2, "{reports:?}");
}
