//! `heki inspect --contracts` end to end: every contract of the configuration with the entries of
//! its allowing keys counted by what they name, the entries that allow nothing, name nothing, or
//! are covered by another entry of their list, and the old violations the baseline records.

mod common;

use common::Project;
use serde_json::{Value, json};

const MODELS: &str = r#"class Order:
    def __init__(self, total: int) -> None:
        self.total = total
        self.status = "new"
        self._card = "tok"


class Invoice:
    def __init__(self) -> None:
        self._number = 0
"#;

const STORE: &str = r#"from shop.core.models import Order


class Store:
    def pay(self, order: Order) -> None:
        order.status = "paid"

    def ship(self, order: Order) -> None:
        order.status = "shipped"

    def refund(self, order: Order) -> None:
        order.status = "refunded"

    def hold(self, order: Order) -> None:
        order.status = "held"

    def release(self, order: Order) -> None:
        order.status = "new"

    def archive(self, order: Order) -> None:
        print(order.total)


def bulk_pay(orders: list[Order]) -> None:
    for order in orders:
        order.status = "paid"
"#;

const DB: &str = r#"import sqlite3


class UnitOfWork:
    def __init__(self, conn: sqlite3.Connection) -> None:
        self.conn = conn

    def commit(self) -> None:
        self.conn.commit()
"#;

const VIEWS: &str = r#"import sqlite3

from shop.core.models import Order


def cancel(order: Order) -> None:
    order.status = "cancelled"


def save(conn: sqlite3.Connection) -> None:
    conn.commit()


def save_again(conn: sqlite3.Connection) -> None:
    conn.commit()
"#;

/// A `write-owners` contract that names each method of `Store` beside `Store.*`, and a
/// `call-owners` contract that still allows a package the project no longer has.
const SHOP_CONFIG: &str = r#"[[write-owners]]
name = "order-status"
targets = ["shop.core.models.Order.status"]
allowed-writers = [
  "shop.core.store.Store.*",
  "shop.core.store.Store.pay",
  "shop.core.store.Store.ship",
  "shop.core.store.Store.refund",
  "shop.core.store.Store.hold",
  "shop.core.store.Store.release",
  "shop.core.store.Store.archive",
  "shop.core.store.bulk_pay",
]
message = "Change an order's status through Store."

[[call-owners]]
name = "commit"
targets = ["sqlite3.Connection.commit"]
allowed-callers = ["shop.core.db", "shop.legacy.*"]
"#;

/// The shop of the worked example, with its configuration in `heki.toml`.
fn shop(name: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", SHOP_CONFIG)
        .write("shop/__init__.py", "")
        .write("shop/core/__init__.py", "")
        .write("shop/core/models.py", MODELS)
        .write("shop/core/store.py", STORE)
        .write("shop/core/db.py", DB)
        .write("shop/web/__init__.py", "")
        .write("shop/web/views.py", VIEWS);
    p
}

/// `heki inspect --contracts ARGS` with JSON output, which must exit with 0.
fn json_of(p: &Project, args: &[&str]) -> (Value, String) {
    let mut all = vec!["inspect", "--contracts", "--output-format", "json"];
    all.extend(args);
    let (code, out, err) = p.heki(&all);
    assert_eq!(code, 0, "{out}{err}");
    (serde_json::from_str(&out).unwrap(), err)
}

/// The entries of the contract `name` of `report`, as `(entry, granularity, used, matches,
/// covered_by)`.
fn entries(report: &Value, name: &str) -> Vec<(String, String, Value, Value, Value)> {
    let contract = (report["contracts"].as_array().unwrap().iter())
        .find(|c| c["name"] == json!(name))
        .unwrap_or_else(|| panic!("no contract {name}: {report:#}"));
    (contract["entries"].as_array().unwrap().iter())
        .map(|e| {
            (
                e["entry"].as_str().unwrap().to_owned(),
                e["granularity"].as_str().unwrap().to_owned(),
                e["used"].clone(),
                e["matches"].clone(),
                e["covered_by"].clone(),
            )
        })
        .collect()
}

#[test]
fn the_worked_example_lists_the_entries_that_allow_nothing_name_nothing_or_are_covered() {
    let p = shop("inspect_contracts_shop");
    let (code, out, err) = p.heki(&[
        "check",
        "--update-baseline",
        "--baseline",
        "heki-baseline.toml",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--baseline", "heki-baseline.toml"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(
        out,
        "\
Contracts of heki.toml: 2 table(s), 10 allowing entry(ies) (1 module(s), 7 named, 2 pattern(s)), judged over the whole project

Contract                      Allowing  Modules  Named  Patterns  Allow nothing  Name nothing  Covered  Baseline sites
write-owners  `order-status`         8        0      7         1              1             0        6               1
call-owners   `commit`               2        1      0         1              1             1        0               2

Allowing: the entries of the allowing keys, groups, included files, and defaults written out.
Modules: a module or package (`pkg.*`). Named: one function, method, class, or attribute.
Patterns: other globs (`Store.*`) and tables.
Allow nothing: allowed no access in this run, as `unused-allowances` judges.
Name nothing: names nothing in the analyzed files, as `unmatched-contract-entries` judges.
Covered: another entry of the same list of code names everything it names, so heki reports the same without it.
Baseline sites: the old violations of the contract that the baseline records.
Allow nothing, Name nothing, and Covered overlap (a covered entry may allow nothing too): they do not add up.

write-owners `order-status` (heki.toml:1):
  heki.toml:6   `shop.core.store.Store.pay` (named): covered by `shop.core.store.Store.*`
  heki.toml:7   `shop.core.store.Store.ship` (named): covered by `shop.core.store.Store.*`
  heki.toml:8   `shop.core.store.Store.refund` (named): covered by `shop.core.store.Store.*`
  heki.toml:9   `shop.core.store.Store.hold` (named): covered by `shop.core.store.Store.*`
  heki.toml:10  `shop.core.store.Store.release` (named): covered by `shop.core.store.Store.*`
  heki.toml:11  `shop.core.store.Store.archive` (named): allows nothing, covered by `shop.core.store.Store.*`

call-owners `commit` (heki.toml:16):
  heki.toml:19  `shop.legacy.*` (pattern): names nothing, allows nothing

Modules named one function at a time:
  write-owners `order-status`: 7 of the 7 functions of `shop.core.store`
"
    );
    let (report, _) = json_of(&p, &["--baseline", "heki-baseline.toml"]);
    assert_eq!(
        report["total"],
        json!({
            "tables": 2, "allowing": 10, "modules": 1, "named": 7, "patterns": 2,
            "allow_nothing": 2, "name_nothing": 1, "covered": 6, "baseline_sites": 3,
        })
    );
    assert_eq!(
        (report["config"].clone(), report["whole_project"].clone()),
        (json!("heki.toml"), json!(true))
    );
    assert_eq!(
        report["baseline"],
        json!({ "path": "heki-baseline.toml", "version": 8 })
    );
    let commit = &report["contracts"][1];
    assert_eq!(
        (commit["kind"].clone(), commit["at"].clone()),
        (
            json!("call-owners"),
            json!({ "file": "heki.toml", "line": 16 })
        )
    );
    assert_eq!(
        commit["entries"][1],
        json!({
            "key": "allowed-callers",
            "entry": "shop.legacy.*",
            "at": { "file": "heki.toml", "line": 19 },
            "granularity": "pattern",
            "used": false,
            "matches": false,
        })
    );
    let status = &report["contracts"][0];
    assert_eq!(
        status["named_by_module"],
        json!([{ "module": "shop.core.store", "named": 7, "functions": 7 }])
    );
    assert_eq!(
        status["entries"][6]["covered_by"],
        json!("shop.core.store.Store.*")
    );
}

const EVERY_KEY_CONFIG: &str = r#"[tool.heki.groups]
store = { reason = "The store builds models.", entries = ["pkg.store.build", "pkg.store.Store.save"] }

[[tool.heki.write-owners]]
name = "fields"
targets = ["pkg.model.Model.fields"]
allowed-writers = ["@store", "pkg.store", "pkg.store.*", "pkg.store.Store.*", "pkg.store.build.*", "build.*", "pkg.*.build", { modules = ["pkg.store"], names = ["build"] }, "pkg.store.{build,gone}", "pkg.store.Store.sav*"]
allowed-protocols = ["pkg.model.Saver", { modules = ["pkg.model"], names = ["Saver"] }]

[[tool.heki.read-owners]]
targets = ["pkg.model.Model._secret"]
allowed-readers = ["@store", "pkg.old.*"]

[[tool.heki.call-owners]]
name = "flush"
targets = ["pkg.model.Model.flush"]
allowed-callers = ["pkg.store.Store.save", "pkg.store.Store"]

[[tool.heki.import-boundaries]]
name = "layers"
importers = ["pkg.store"]
forbidden-imports = ["pkg.web.*"]
allowed-imports = ["pkg.web.helper", "pkg.web", "requests", "pkg.web.*", "pkg.w*"]
exclude = ["pkg.cli", { importer = "pkg.store", imported = "pkg.web" }]

[[tool.heki.invalidation]]
name = "cache"
targets = ["pkg.model.Model.cache"]
invalidators = ["pkg.model.Model.clear"]
allowed-writers = ["pkg.store.build"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["pkg.store.build"]
forbid-calls = ["time.sleep"]
allow-calls = ["pkg.store.nap", "pkg.store.*"]
forbid-writes = ["pkg.model.Model.*"]
allow-writes = ["pkg.model.Model.cache", 'pkg.model.Model.cache["k"]', "pkg.model.*", "pkg.model.Model.*", { modules = ["pkg.model"], names = ["REGISTRY"] }, "pkg.model"]
forbid-reads = ["os.environ"]
allow-reads = ["os.environ"]

[[tool.heki.readonly-returns]]
producers = ["pkg.store.build"]
"#;

const EVERY_KEY_MODEL: &str = r#"from typing import Protocol

REGISTRY = {}


class Saver(Protocol):
    def save(self) -> None: ...


class Model:
    def __init__(self) -> None:
        self.fields = []
        self.cache = {}
        self._secret = 1

    def flush(self) -> None:
        pass

    def clear(self) -> None:
        self.cache = {}
"#;

const EVERY_KEY_STORE: &str = r#"import os
import time

from pkg import web
from pkg.model import Model


def nap() -> None:
    time.sleep(1)


def build() -> Model:
    def inner() -> None:
        pass

    inner()
    m = Model()
    m.fields = [os.environ.get("X")]
    m.cache = {}
    m.clear()
    nap()
    return m


class Store:
    def save(self, m: Model) -> None:
        m.fields = []
        m.flush()
        print(m._secret)
"#;

/// A project with a contract of every kind, whose allowing keys hold every form of entry.
fn every_key(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{EVERY_KEY_CONFIG}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", EVERY_KEY_MODEL)
    .write("pkg/store.py", EVERY_KEY_STORE)
    .write("pkg/web/__init__.py", "def helper() -> None:\n    pass\n")
    .write("pkg/cli.py", "from pkg import store\n");
    p
}

#[test]
fn every_allowing_key_is_counted_by_what_its_entries_name() {
    let p = every_key("inspect_contracts_every_key");
    let (report, err) = json_of(&p, &[]);
    assert_eq!(err, "");
    let row = |entry: &str, granularity: &str, used: bool, matches: bool, by: Option<&str>| {
        let by = by.map_or(Value::Null, |by| json!(by));
        (
            entry.to_owned(),
            granularity.to_owned(),
            json!(used),
            json!(matches),
            by,
        )
    };
    let store = Some("pkg.store");
    assert_eq!(
        entries(&report, "fields"),
        [
            row("pkg.store.build", "named", false, true, store),
            row("pkg.store.Store.save", "named", true, true, store),
            row("pkg.store", "module", true, true, None),
            // The same code as `pkg.store`, written after it.
            row("pkg.store.*", "module", true, true, store),
            row("pkg.store.Store.*", "pattern", true, true, store),
            // `build` and the function nested in it.
            row("pkg.store.build.*", "named", false, true, store),
            // The same, by the qualname of `build`.
            row("build.*", "named", false, true, store),
            row("pkg.*.build", "pattern", false, true, store),
            row(
                r#"{ modules = ["pkg.store"], names = ["build"] }"#,
                "pattern",
                false,
                true,
                store,
            ),
            // `pkg.store.gone` names nothing, but `pkg.store.build` names a function.
            row("pkg.store.{build,gone}", "pattern", false, true, store),
            row("pkg.store.Store.sav*", "pattern", true, true, store),
            row("pkg.model.Saver", "named", false, true, None),
            row(
                r#"{ modules = ["pkg.model"], names = ["Saver"] }"#,
                "pattern",
                false,
                true,
                None,
            ),
        ]
    );
    assert_eq!(
        entries(&report, "pkg.model.Model._secret"),
        [
            row("pkg.store.build", "named", false, true, None),
            row("pkg.store.Store.save", "named", true, true, None),
            row("pkg.old.*", "pattern", false, false, None),
        ]
    );
    assert_eq!(
        entries(&report, "flush"),
        [
            // A class names its methods.
            row(
                "pkg.store.Store.save",
                "named",
                true,
                true,
                Some("pkg.store.Store")
            ),
            row("pkg.store.Store", "named", true, true, None),
        ]
    );
    assert_eq!(
        entries(&report, "layers"),
        [
            // A name a module of the project binds, a module of the project or outside it.
            row("pkg.web.helper", "named", false, true, None),
            row("pkg.web", "module", true, true, None),
            row("requests", "module", false, true, None),
            row("pkg.web.*", "module", true, true, None),
            row("pkg.w*", "pattern", true, true, None),
            row("pkg.cli", "module", false, true, None),
            row(
                r#"{ importer = "pkg.store", imported = "pkg.web" }"#,
                "pattern",
                true,
                true,
                None,
            ),
        ]
    );
    assert_eq!(
        entries(&report, "cache"),
        [row("pkg.store.build", "named", false, true, None)]
    );
    assert_eq!(
        entries(&report, "pure"),
        [
            // An `allow-calls` entry also names functions outside the project: none is covered.
            row("pkg.store.nap", "named", true, true, None),
            row("pkg.store.*", "module", true, true, None),
            // The writes of `build` are to the model it makes.
            row("pkg.model.Model.cache", "named", false, true, None),
            row(r#"pkg.model.Model.cache["k"]"#, "named", false, true, None),
            row("pkg.model.*", "module", false, true, None),
            row("pkg.model.Model.*", "pattern", false, true, None),
            row(
                r#"{ modules = ["pkg.model"], names = ["REGISTRY"] }"#,
                "pattern",
                false,
                true,
                None,
            ),
            row("pkg.model", "module", false, true, None),
            row("os.environ", "named", true, true, None),
        ]
    );
    let counts = |name: &str| {
        let c = (report["contracts"].as_array().unwrap().iter())
            .find(|c| c["name"] == json!(name))
            .unwrap();
        let keys = [
            "allowing",
            "modules",
            "named",
            "patterns",
            "allow_nothing",
            "name_nothing",
            "covered",
        ];
        keys.map(|k| c[k].clone())
    };
    // No allowing key: nothing to judge.
    let none = Value::Null;
    assert_eq!(
        counts("pkg.store.build"),
        [
            json!(0),
            json!(0),
            json!(0),
            json!(0),
            none.clone(),
            none.clone(),
            none
        ]
    );
    // No list of the code an access is judged in: nothing covered.
    assert_eq!(counts("layers")[6], Value::Null);
    assert_eq!(counts("pure")[6], Value::Null);
    assert_eq!(
        report["total"],
        json!({
            "tables": 7, "allowing": 35, "modules": 9, "named": 15, "patterns": 11,
            "allow_nothing": 20, "name_nothing": 1, "covered": 11, "baseline_sites": null,
        })
    );
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    for line in [
        "readonly-returns   `pkg.store.build`                 0        0      0         0              -             -        -               -",
        r#"  pyproject.toml:5   `pkg.store.build` (named, group `store`, reason "The store builds models."): allows nothing, covered by `pkg.store`"#,
        "  pyproject.toml:15  `pkg.old.*` (pattern): names nothing, allows nothing",
        "  ... and 2 more: `--output-format json` lists every entry",
    ] {
        assert!(out.contains(&format!("{line}\n")), "{line}\n{out}");
    }
}

#[test]
fn a_run_over_part_of_the_project_or_without_a_rule_judges_nothing_it_cannot() {
    let p = shop("inspect_contracts_partial");
    let (code, out, err) = p.heki(&["inspect", "--contracts", "shop/web"]);
    assert_eq!(code, 0, "{out}{err}");
    // Only the analyzed files tell a module from a name: `shop.core.db` is not one of them.
    assert!(
        out.starts_with(
            "\
Contracts of heki.toml: 2 table(s), 10 allowing entry(ies) (0 module(s), 8 named, 2 pattern(s)), judged over part of the project

Contract                      Allowing  Modules  Named  Patterns  Allow nothing  Name nothing  Covered  Baseline sites
write-owners  `order-status`         8        0      7         1              -             -        -               -
call-owners   `commit`               2        0      1         1              -             -        -               -
"
        ),
        "{out}"
    );
    assert!(!out.contains("covered by"), "{out}");
    assert_eq!(
        err,
        "note: `unused-allowances` judged no entry: PATHS leave out project files (`shop/__init__.py`, `shop/core/__init__.py`, `shop/core/db.py`, ...), and code there may use an entry. Check the project root `.`, or exclude the files no contract is about (`extend-exclude`)\n"
    );
    let (report, _) = json_of(&p, &["shop/web"]);
    assert_eq!(report["whole_project"], json!(false));
    assert_eq!(
        (report["contracts"][0]["entries"][1]).clone(),
        json!({
            "key": "allowed-writers",
            "entry": "shop.core.store.Store.pay",
            "at": { "file": "heki.toml", "line": 6 },
            "granularity": "named",
            "used": null,
            "matches": null,
        })
    );

    // `MUT205` still judges which entries of `write-owners` name nothing.
    let (code, out, err) = p.heki(&["inspect", "--contracts", "--ignore", "MUT201"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains(
            "write-owners  `order-status`         8        0      7         1              -             0        6               -\n"
        ),
        "{out}"
    );
    assert_eq!(
        err,
        "note: `unused-allowances` judged no entry of 1 contract(s), whose rule does not run (`select`, `ignore`, `--select`, `--ignore`)\n"
    );
}

#[test]
fn the_baseline_sites_of_a_contract_need_a_baseline_naming_contracts() {
    let p = shop("inspect_contracts_baselines");
    p.write(
        "heki.toml",
        &format!(
            "{SHOP_CONFIG}
[[call-owners]]
targets = [\"sqlite3.Connection.rollback\"]
allowed-callers = [\"shop.core.db\"]
"
        ),
    );
    // An entry of a contract without a name, by its position as an older heki wrote it, one of
    // two contracts, and one of a rule of no contract.
    p.write(
        "heki-baseline.toml",
        r#"version = 7
written-by = "0.30.0"
entries = [
  { rule_code = "MUT201", path = "shop/web/views.py", qualname = "cancel", target = "shop.core.models.Order.status", count = 2, contracts = [1] },
  { rule_code = "EFF101", path = "shop/web/views.py", qualname = "save", target = "time.sleep" },
  { rule_code = "MUT204", path = "shop/web/views.py", qualname = "save", target = "sqlite3.Connection.commit", contracts = ["commit", "sqlite3.Connection.rollback"] },
]
"#,
    );
    let (report, err) = json_of(&p, &["--baseline", "heki-baseline.toml"]);
    assert_eq!(err, "");
    let sites: Vec<Value> = (report["contracts"].as_array().unwrap().iter())
        .map(|c| json!([c["name"], c["baseline_sites"]]))
        .collect();
    assert_eq!(
        sites,
        [
            json!(["order-status", 2]),
            json!(["commit", 1]),
            json!(["sqlite3.Connection.rollback", 1]),
        ]
    );
    // The entry of two contracts counts once in all.
    assert_eq!(report["total"]["baseline_sites"], json!(3));

    p.write(
        "old-baseline.toml",
        r#"version = 3

[[entries]]
rule_code = "MUT201"
path = "shop/web/views.py"
qualname = "cancel"
target = "shop.core.models.Order.status"
count = 1
"#,
    );
    let (report, err) = json_of(&p, &["--baseline", "old-baseline.toml"]);
    assert_eq!(
        (
            report["baseline"].clone(),
            report["total"]["baseline_sites"].clone()
        ),
        (
            json!({ "path": "old-baseline.toml", "version": 3 }),
            Value::Null
        )
    );
    assert_eq!(
        err,
        "note: `old-baseline.toml` has version 3, whose entries name no contract: `heki baseline upgrade` rewrites it as version 8, which counts the baseline sites of each contract\n"
    );

    // Without a baseline there is nothing to count, and nothing to note.
    let (report, err) = json_of(&p, &[]);
    assert_eq!(
        (
            report["baseline"].clone(),
            report["total"]["baseline_sites"].clone(),
            err
        ),
        (Value::Null, Value::Null, String::new())
    );
}

#[test]
fn the_text_shows_the_largest_contracts_and_the_json_every_one() {
    let p = Project::new("inspect_contracts_many");
    let mut config = String::new();
    for i in 0..21 {
        config += &format!(
            "[[call-owners]]\nname = \"c{i:02}\"\ntargets = [\"pkg.many.f0\"]\nallowed-callers = [\"pkg.many.f1\", \"pkg.many.f2\", \"pkg.many.f3\"]\n\n"
        );
    }
    let gone: Vec<String> = (0..11).map(|i| format!("\"pkg.gone{i}.*\"")).collect();
    config += &format!(
        "[[call-owners]]\nname = \"gone\"\ntargets = [\"pkg.many.f0\"]\nallowed-callers = [{}]\n",
        gone.join(", ")
    );
    p.write("heki.toml", &config)
        .write("pkg/__init__.py", "")
        .write(
            "pkg/many.py",
            "def f0():\n    pass\n\n\ndef f1():\n    pass\n\n\ndef f2():\n    pass\n\n\ndef f3():\n    pass\n",
        );
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    for line in [
        "Contracts of heki.toml: 22 table(s), 74 allowing entry(ies) (0 module(s), 63 named, 11 pattern(s)), judged over the whole project",
        "call-owners  `gone`        11        0      0        11             11            11        0               -",
        "... and 2 more contract(s): `--output-format json` lists every contract",
        "  ... and 1 more: `--output-format json` lists every entry",
        "  call-owners `c00`: 3 of the 4 functions of `pkg.many`",
        "  ... and 16 more: `--output-format json` lists them in `named_by_module`",
    ] {
        assert!(out.contains(&format!("{line}\n")), "{line}\n{out}");
    }
    assert!(!out.contains("`c20`"), "{out}");
    let (report, _) = json_of(&p, &[]);
    assert_eq!(report["contracts"].as_array().unwrap().len(), 22);
    assert_eq!(
        report["contracts"][20]["named_by_module"],
        json!([{ "module": "pkg.many", "named": 3, "functions": 4 }])
    );
}

#[test]
fn a_project_without_contracts_has_nothing_to_list() {
    let p = Project::new("inspect_contracts_none");
    p.write("app.py", "x = 1\n");
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!((code, err.as_str()), (0, ""), "{out}");
    assert_eq!(
        out,
        "Contracts of pyproject.toml: 0 table(s), 0 allowing entry(ies) (0 module(s), 0 named, 0 pattern(s)), judged over the whole project\n"
    );
}

#[test]
fn a_configuration_that_does_not_load_is_an_error() {
    let p = Project::new("inspect_contracts_bad_config");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.write-owners]]\ntargets = [\"m.Model.x\"]\nallowed-writers = [\"m.[z\"]\n",
    )
    .write("m.py", "class Model:\n    x = 1\n");
    let (code, out, err) = p.heki(&["inspect", "--contracts"]);
    assert_eq!((code, out.as_str()), (2, ""), "{err}");
    assert!(
        err.starts_with(
            "error: pyproject.toml:6:20: invalid glob `m.[z` in write-owners.allowed-writers"
        ),
        "{err}"
    );
}

/// Entries of which some part names nothing, beside entries naming nothing as a whole.
const PARTS_CONFIG: &str = r#"
[[write-owners]]
name = "parts"
targets = ["shop.core.models.Order.status"]
allowed-writers = [
  "shop.core.store.{gone,removed}",
  "shop.core.store.{bulk_pay,missing}",
  { modules = ["shop.core.store"], exclude = ["shop.core.store.gone"] },
  { modules = ["shop.core.store"], exclude = ["shop.core.store.*"] },
  { modules = ["shop.core.store"], exclude = ["shop.core.store.gone", "shop.core.store.*"] },
]
allowed-protocols = [
  { modules = ["shop.core.models"], exclude = ["shop.core.models.Gone"] },
  { modules = ["shop.core.models"], exclude = ["shop.core.models.Gone", "shop.core.models.*"] },
]
"#;

/// An entry names nothing only as a whole: when every name of its `{...}` group names nothing,
/// or a table selects nothing after all its `exclude` entries, also one of which leaves out
/// nothing (a table of functions or of classes). An entry of which only a part names nothing
/// (some names of a group, an `exclude` entry leaving out nothing while the table still selects)
/// names what the rest names.
#[test]
fn an_entry_names_nothing_only_when_no_part_of_it_names_something() {
    let p = shop("inspect_contracts_parts");
    p.write("heki.toml", &format!("{SHOP_CONFIG}{PARTS_CONFIG}"));
    let (report, _) = json_of(&p, &[]);
    let matches: Vec<(String, Value)> = (entries(&report, "parts").into_iter())
        .map(|(entry, _, _, matches, _)| (entry, matches))
        .collect();
    assert_eq!(
        matches,
        vec![
            ("shop.core.store.{gone,removed}".to_owned(), json!(false)),
            ("shop.core.store.{bulk_pay,missing}".to_owned(), json!(true)),
            (
                r#"{ modules = ["shop.core.store"], exclude = ["shop.core.store.gone"] }"#
                    .to_owned(),
                json!(true)
            ),
            (
                r#"{ modules = ["shop.core.store"], exclude = ["shop.core.store.*"] }"#.to_owned(),
                json!(false)
            ),
            (
                r#"{ modules = ["shop.core.store"], exclude = ["shop.core.store.gone", "shop.core.store.*"] }"#
                    .to_owned(),
                json!(false)
            ),
            (
                r#"{ modules = ["shop.core.models"], exclude = ["shop.core.models.Gone"] }"#
                    .to_owned(),
                json!(true)
            ),
            (
                r#"{ modules = ["shop.core.models"], exclude = ["shop.core.models.Gone", "shop.core.models.*"] }"#
                    .to_owned(),
                json!(false)
            ),
        ]
    );
    let parts = (report["contracts"].as_array().unwrap().iter())
        .find(|c| c["name"] == json!("parts"))
        .unwrap();
    assert_eq!(parts["name_nothing"], json!(4), "{parts:#}");
}
