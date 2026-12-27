//! `heki inspect --project` end to end: one JSON Lines record per scope of the project, with its
//! reads, writes, calls, and accesses on objects of unknown class, on stdout or in a file.

mod common;

use common::Project;
use serde_json::{Value, json};

const SETTINGS: &str = r#"from typing import Final

LIMIT = 10
INIT: Final = "init"
"#;

const MODELS: &str = r#"class Order:
    KIND = "order"

    def __init__(self, token):
        self._token = token
        self._state = "new"
        self.extras = {}

    @property
    def state(self):
        return self._state

    @state.setter
    def state(self, value):
        self._state = value

    def reset(self):
        self._state = "new"
"#;

const STORE: &str = r#"import sqlite3

from shop import settings
from shop.models import Order
from shop.settings import INIT, LIMIT

REGISTRY = {}


class Store:
    def __init__(self, path):
        self.conn = sqlite3.connect(path)

    def pay(self, order: Order):
        order._state = "paid"
        self.conn.commit()


class Audited(Store):
    def pay(self, order: Order):
        order.extras["audit"] = True


def checkout(store: Store, order: Order):
    if order._token and len(REGISTRY) < LIMIT:
        store.pay(order)
    order.extras["init"] = True
    order.extras[INIT] = 1
    return Order.KIND, settings.LIMIT


def reset():
    global REGISTRY
    REGISTRY = {}
    settings.LIMIT = 5


def anything(box, name):
    box.save()
    box.label = box.name
    setattr(box, name, 1)


def touch(order: Order):
    order._token = None
    yield order


def preview(order: Order):
    touch(order)
    for _ in touch(order):
        pass


def wrap(order: Order):
    return touch(order)


def walk(order: Order):
    for _ in wrap(order):
        pass


def renew(old: Order):
    new = Order("t")
    old.reset()
    return new


by_state = lambda o: o.state
"#;

fn shop() -> Project {
    let p = Project::new("inspect_project");
    p.write("shop/__init__.py", "")
        .write("shop/settings.py", SETTINGS)
        .write("shop/models.py", MODELS)
        .write("shop/store.py", STORE);
    p
}

/// The records of `heki inspect --project <args>`, which must exit with 0.
fn facts(p: &Project, args: &[&str]) -> Vec<Value> {
    let (code, out, err) = p.heki(&[&["inspect", "--project"], args].concat());
    assert_eq!(code, 0, "{out}\n{err}");
    records(&out)
}

fn records(out: &str) -> Vec<Value> {
    out.lines()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("{e}: {l}")))
        .collect()
}

fn record<'r>(records: &'r [Value], fqn: &str) -> &'r Value {
    let mut named = records.iter().filter(|r| r["fqn"] == fqn);
    let found = named.next().unwrap_or_else(|| panic!("no record of {fqn}"));
    assert!(named.next().is_none(), "two records of {fqn}");
    found
}

/// The 1-based line of the first line of `source` holding `text`.
fn line_of(source: &str, text: &str) -> u64 {
    let at = source.lines().position(|l| l.contains(text));
    at.unwrap_or_else(|| panic!("no line holds {text:?}")) as u64 + 1
}

/// `{"line": .., "column": ..}` of the first `text` in `source` (the byte column, 1-based).
fn at(source: &str, text: &str) -> Value {
    let line = line_of(source, text);
    let column = source
        .lines()
        .nth(line as usize - 1)
        .unwrap()
        .find(text)
        .unwrap()
        + 1;
    json!({"line": line, "column": column})
}

#[test]
fn every_scope_has_one_record_with_its_file_and_line() {
    let p = shop();
    let all = facts(&p, &[]);
    assert!(
        all.iter().all(|r| r["schema"] == "facts-preview-1"),
        "{all:#?}"
    );
    let place = |fqn: &str| {
        let r = record(&all, fqn);
        (
            r["path"].as_str().unwrap().to_owned(),
            r["line"].as_u64().unwrap(),
        )
    };
    let store = |text: &str| ("shop/store.py".to_owned(), line_of(STORE, text));
    assert_eq!(
        place("shop.store.<module>"),
        ("shop/store.py".to_owned(), 1)
    );
    assert_eq!(place("shop.store.checkout"), store("def checkout"));
    assert_eq!(place("shop.store.Store.pay"), store("    def pay"));
    // A lambda is a scope of its own, named after the scope it is defined in.
    let lambda = record(&all, "shop.store.<module>.<locals>.<lambda>");
    assert_eq!(lambda["qualname"], "<module>.<locals>.<lambda>");
    assert_eq!(lambda["module"], "shop.store");
    assert_eq!(lambda["line"], line_of(STORE, "by_state = lambda"));
    // A property's getter and setter are one function, at the getter's `def` after its decorator.
    let state = ("shop/models.py".to_owned(), line_of(MODELS, "def state"));
    assert_eq!(place("shop.models.Order.state"), state);
    let setter = line_of(MODELS, "def state(self, value)");
    assert_eq!(
        record(&all, "shop.models.Order.state")["other_lines"],
        json!([setter])
    );
    assert_eq!(
        record(&all, "shop.store.checkout")["other_lines"],
        json!([])
    );
    // A class body runs in the scope defining the class: it has no record of its own.
    assert!(all.iter().all(|r| r["fqn"] != "shop.models.Order"));
    // Every argument is a path: a directory is analyzed alone, and a file names its project.
    p.write("tools/run.py", "def main():\n    pass\n");
    let fqns = |records: &[Value]| -> Vec<String> {
        records
            .iter()
            .map(|r| r["fqn"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        fqns(&facts(&p, &["tools"])),
        ["tools.run.<module>", "tools.run.main"]
    );
    let whole = fqns(&facts(&p, &[]));
    assert_eq!(fqns(&facts(&p, &["shop/models.py"])), whole);
}

#[test]
fn reads_list_class_attributes_and_module_names() {
    let p = shop();
    let all = facts(&p, &["--output-format", "json"]);
    let checkout = record(&all, "shop.store.checkout");
    let attrs: Vec<(&str, &str, bool, Value)> = (checkout["reads"]["attrs"].as_array().unwrap())
        .iter()
        .map(|r| {
            assert_eq!(r["class"], "shop.models.Order", "{r}");
            assert_eq!(r["kind"], "direct_attr", "{r}");
            assert_eq!(r["through_protocol"], false, "{r}");
            (
                r["attr"].as_str().unwrap(),
                r["class"].as_str().unwrap(),
                r["class_object"].as_bool().unwrap(),
                r["at"].clone(),
            )
        })
        .collect();
    let order = "shop.models.Order";
    assert_eq!(
        attrs,
        [
            ("_token", order, false, at(STORE, "order._token")),
            // Writing an entry of `order.extras` reads the attribute first.
            ("extras", order, false, at(STORE, "order.extras[\"init\"]")),
            ("extras", order, false, at(STORE, "order.extras[INIT]")),
            ("KIND", order, true, at(STORE, "Order.KIND")),
        ]
    );
    let globals: Vec<(&str, &str)> = (checkout["reads"]["globals"].as_array().unwrap())
        .iter()
        .map(|g| (g["module"].as_str().unwrap(), g["name"].as_str().unwrap()))
        .collect();
    assert_eq!(
        globals,
        [
            ("shop.store", "REGISTRY"),
            ("shop.settings", "LIMIT"),
            ("shop.settings", "INIT"),
            ("shop.models", "Order"),
            // `settings.LIMIT`: the imported module, then its name.
            ("shop", "settings"),
            ("shop.settings", "LIMIT"),
        ]
    );
    let registry = &checkout["reads"]["globals"][0];
    assert_eq!(registry["at"], at(STORE, "REGISTRY)"));
    // A method's read of `self`'s attribute is a read of its class's.
    let pay = record(&all, "shop.store.Store.pay");
    assert_eq!(pay["reads"]["attrs"][0]["class"], "shop.store.Store");
    assert_eq!(pay["reads"]["attrs"][0]["attr"], "conn");
}

#[test]
fn writes_are_own_at_their_place_or_reached_through_calls() {
    let p = shop();
    let all = facts(&p, &[]);
    let checkout = record(&all, "shop.store.checkout");
    let call = json!({
        "line": line_of(STORE, "store.pay(order)"),
        "column": 9,
    });
    let via = |callee: &str| json!([{"callee": callee, "library": false, "candidates": 2, "at": call.clone()}]);
    let write = |attr: &str, kind: &str, key: Value, at_: Value, via_: Value| {
        let direct = !at_.is_null();
        json!({
            "class": "shop.models.Order", "attr": attr, "kind": kind, "key": key,
            "fresh": false, "direct": direct, "at": at_, "via": via_,
        })
    };
    assert_eq!(
        checkout["writes"]["attrs"],
        json!([
            // A constant key, as a string literal and as a `Final` constant.
            write(
                "extras",
                "container_mut",
                json!("init"),
                at(STORE, "order.extras[\"init\"]"),
                json!([])
            ),
            write(
                "extras",
                "container_mut",
                json!("init"),
                at(STORE, "order.extras[INIT]"),
                json!([])
            ),
            // The call may run either `pay`: each makes the write it reaches.
            write(
                "_state",
                "direct_attr",
                Value::Null,
                Value::Null,
                via("shop.store.Store.pay")
            ),
            write(
                "extras",
                "container_mut",
                Value::Null,
                Value::Null,
                via("shop.store.Audited.pay")
            ),
        ])
    );
    let pay = record(&all, "shop.store.Store.pay");
    let own = &pay["writes"]["attrs"];
    assert_eq!(
        *own,
        json!([write(
            "_state",
            "direct_attr",
            Value::Null,
            at(STORE, "order._state"),
            json!([])
        )])
    );
    // A generator's body runs where it is iterated, not at the call that makes it.
    let preview = record(&all, "shop.store.preview");
    let reached = &preview["writes"]["attrs"][0];
    assert_eq!(
        (&reached["attr"], &reached["direct"]),
        (&json!("_token"), &json!(false))
    );
    let via: Vec<(&str, u64)> = (reached["via"].as_array().unwrap().iter())
        .map(|c| {
            (
                c["callee"].as_str().unwrap(),
                c["at"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        via,
        [("shop.store.touch", line_of(STORE, "for _ in touch"))]
    );
    // Module names written: one the function declares `global`, one through the module.
    let reset = record(&all, "shop.store.reset");
    assert_eq!(
        reset["writes"]["globals"],
        json!([
            {"module": "shop.store", "name": "REGISTRY", "at": {"line": line_of(STORE, "    REGISTRY = {}"), "column": 5}},
            {"module": "shop.settings", "name": "LIMIT", "at": at(STORE, "settings.LIMIT = 5")},
        ])
    );
}

#[test]
fn a_generator_a_function_returns_writes_where_its_result_is_iterated() {
    let p = shop();
    let all = facts(&p, &[]);
    // A generator a function returns runs where the function's result is iterated.
    let walk = record(&all, "shop.store.walk");
    let reached = &walk["writes"]["attrs"][0];
    assert_eq!(reached["attr"], "_token");
    let via: Vec<(&str, u64)> = (reached["via"].as_array().unwrap().iter())
        .map(|c| {
            (
                c["callee"].as_str().unwrap(),
                c["at"]["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(via, [("shop.store.wrap", line_of(STORE, "for _ in wrap"))]);
}

#[test]
fn writes_of_new_and_existing_objects_keep_their_own_calls() {
    let p = shop();
    let all = facts(&p, &[]);
    // The writes of an object under construction and of an existing one are apart, each with
    // the calls that make it.
    let renew = record(&all, "shop.store.renew");
    let state: Vec<(&Value, Vec<&str>)> = (renew["writes"]["attrs"].as_array().unwrap().iter())
        .filter(|w| w["attr"] == "_state")
        .map(|w| {
            let via = w["via"].as_array().unwrap().iter();
            (
                &w["fresh"],
                via.map(|c| c["callee"].as_str().unwrap()).collect(),
            )
        })
        .collect();
    assert_eq!(
        state,
        [
            (&json!(false), vec!["shop.models.Order.reset"]),
            (&json!(true), vec!["shop.models.Order.__init__"]),
        ],
        "{renew:#}"
    );
}

#[test]
fn an_initializer_writes_its_own_self_fresh_and_once() {
    let p = shop();
    let all = facts(&p, &[]);
    // `__init__` writes the object it initializes: each attribute is one record, at its place
    // and fresh, as the summaries count it, with no indirect copy beside it.
    let init = record(&all, "shop.models.Order.__init__");
    let writes = init["writes"]["attrs"].as_array().unwrap();
    assert!(!writes.is_empty(), "{init:#}");
    for w in writes {
        assert_eq!(
            (&w["fresh"], &w["direct"]),
            (&json!(true), &json!(true)),
            "{init:#}"
        );
    }
}

const JOBS: &str = r#"from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor


class Box:
    def __init__(self):
        self.x = 0

    def refresh(self):
        self.x = 1


def bump(box: Box):
    box.x = 1


def submitted(box: Box):
    box.x = 2
    with ProcessPoolExecutor() as pool:
        pool.submit(bump, box)
        pool.submit(box.refresh)
        pool.map(bump, [box])


def both(box: Box):
    bump(box)
    with ProcessPoolExecutor() as pool:
        pool.submit(bump, box)


def threaded(box: Box):
    box.x = 2
    with ThreadPoolExecutor() as pool:
        pool.submit(bump, box)
"#;

/// The whole output, one line per record (`fqn path line other_lines`) and one per entry of
/// each of its lists, so that a test states every fact of a small project.
fn flat(records: &[Value]) -> String {
    let lists = [
        "reads/attrs",
        "reads/globals",
        "writes/attrs",
        "writes/globals",
        "calls",
        "unresolved",
    ];
    let mut out = String::new();
    for r in records {
        assert_eq!(r["schema"], "facts-preview-1");
        let (fqn, path) = (r["fqn"].as_str().unwrap(), r["path"].as_str().unwrap());
        out += &format!("{fqn} {path} {} {}\n", r["line"], r["other_lines"]);
        for list in lists {
            for entry in r.pointer(&format!("/{list}")).unwrap().as_array().unwrap() {
                out += &format!("  {list} {entry}\n");
            }
        }
    }
    out
}

#[test]
fn a_worker_in_another_process_writes_no_object_of_the_caller() {
    let p = Project::new("inspect_project_pool");
    p.write("app/__init__.py", "").write("app/jobs.py", JOBS);
    // A process pool's worker changes a pickled copy of its arguments, the object of a bound
    // method among them: `submitted` keeps its own write alone, and `both` reaches the write
    // through its direct call only. A thread pool's worker changes the caller's object.
    let expected = r#"app.<module> app/__init__.py 1 []
app.jobs.<module> app/jobs.py 1 []
app.jobs.Box.__init__ app/jobs.py 5 []
  writes/attrs {"at":{"column":9,"line":6},"attr":"x","class":"app.jobs.Box","direct":true,"fresh":true,"key":null,"kind":"direct_attr","via":[]}
app.jobs.Box.refresh app/jobs.py 8 []
  writes/attrs {"at":{"column":9,"line":9},"attr":"x","class":"app.jobs.Box","direct":true,"fresh":false,"key":null,"kind":"direct_attr","via":[]}
app.jobs.bump app/jobs.py 12 []
  writes/attrs {"at":{"column":5,"line":13},"attr":"x","class":"app.jobs.Box","direct":true,"fresh":false,"key":null,"kind":"direct_attr","via":[]}
app.jobs.submitted app/jobs.py 16 []
  reads/attrs {"at":{"column":21,"line":20},"attr":"refresh","class":"app.jobs.Box","class_object":false,"keys":null,"kind":"direct_attr","through_protocol":false}
  reads/globals {"at":{"column":21,"line":19},"module":"app.jobs","name":"bump"}
  reads/globals {"at":{"column":18,"line":21},"module":"app.jobs","name":"bump"}
  writes/attrs {"at":{"column":5,"line":17},"attr":"x","class":"app.jobs.Box","direct":true,"fresh":false,"key":null,"kind":"direct_attr","via":[]}
  calls {"at":{"column":10,"line":18},"callee":"concurrent.futures.ProcessPoolExecutor","candidates":1,"library":true}
  calls {"at":{"column":9,"line":19},"callee":"app.jobs.bump","candidates":1,"library":false}
  calls {"at":{"column":9,"line":19},"callee":"concurrent.futures.ProcessPoolExecutor.submit","candidates":1,"library":true}
  calls {"at":{"column":9,"line":20},"callee":"app.jobs.Box.refresh","candidates":1,"library":false}
  calls {"at":{"column":9,"line":20},"callee":"concurrent.futures.ProcessPoolExecutor.submit","candidates":1,"library":true}
  calls {"at":{"column":9,"line":21},"callee":"app.jobs.bump","candidates":1,"library":false}
  calls {"at":{"column":9,"line":21},"callee":"concurrent.futures.ProcessPoolExecutor.map","candidates":1,"library":true}
app.jobs.both app/jobs.py 24 []
  reads/globals {"at":{"column":21,"line":27},"module":"app.jobs","name":"bump"}
  writes/attrs {"at":null,"attr":"x","class":"app.jobs.Box","direct":false,"fresh":false,"key":null,"kind":"direct_attr","via":[{"at":{"column":5,"line":25},"callee":"app.jobs.bump","candidates":1,"library":false}]}
  calls {"at":{"column":5,"line":25},"callee":"app.jobs.bump","candidates":1,"library":false}
  calls {"at":{"column":10,"line":26},"callee":"concurrent.futures.ProcessPoolExecutor","candidates":1,"library":true}
  calls {"at":{"column":9,"line":27},"callee":"app.jobs.bump","candidates":1,"library":false}
  calls {"at":{"column":9,"line":27},"callee":"concurrent.futures.ProcessPoolExecutor.submit","candidates":1,"library":true}
app.jobs.threaded app/jobs.py 30 []
  reads/globals {"at":{"column":21,"line":33},"module":"app.jobs","name":"bump"}
  writes/attrs {"at":{"column":5,"line":31},"attr":"x","class":"app.jobs.Box","direct":true,"fresh":false,"key":null,"kind":"direct_attr","via":[]}
  writes/attrs {"at":null,"attr":"x","class":"app.jobs.Box","direct":false,"fresh":false,"key":null,"kind":"direct_attr","via":[{"at":{"column":9,"line":33},"callee":"app.jobs.bump","candidates":1,"library":false}]}
  calls {"at":{"column":10,"line":32},"callee":"concurrent.futures.ThreadPoolExecutor","candidates":1,"library":true}
  calls {"at":{"column":9,"line":33},"callee":"app.jobs.bump","candidates":1,"library":false}
  calls {"at":{"column":9,"line":33},"callee":"concurrent.futures.ThreadPoolExecutor.submit","candidates":1,"library":true}
"#;
    assert_eq!(flat(&facts(&p, &[])), expected);
}

#[test]
fn calls_list_project_and_library_functions() {
    let p = shop();
    let all = facts(&p, &[]);
    let calls = |fqn: &str| -> Vec<(String, bool, u64)> {
        (record(&all, fqn)["calls"].as_array().unwrap())
            .iter()
            .map(|c| {
                let callee = c["callee"].as_str().unwrap().to_owned();
                (
                    callee,
                    c["library"].as_bool().unwrap(),
                    c["candidates"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    let own = |c: &str, library: bool, n: u64| (c.to_owned(), library, n);
    assert_eq!(
        calls("shop.store.checkout"),
        [
            own("builtins.len", true, 1),
            own("shop.store.Audited.pay", false, 2),
            own("shop.store.Store.pay", false, 2),
        ]
    );
    assert_eq!(
        calls("shop.store.Store.__init__"),
        [own("sqlite3.connect", true, 1)]
    );
    // A method of a library object, by its class.
    assert_eq!(
        calls("shop.store.Store.pay"),
        [own("sqlite3.Connection.commit", true, 1)]
    );
    let commit = &record(&all, "shop.store.Store.pay")["calls"][0];
    assert_eq!(commit["at"], at(STORE, "self.conn.commit()"));
}

#[test]
fn accesses_on_objects_of_unknown_class_are_listed() {
    let p = shop();
    let all = facts(&p, &[]);
    // A name heki cannot read (`setattr(box, name, 1)`) is no attribute access by name.
    assert_eq!(
        record(&all, "shop.store.anything")["unresolved"],
        json!([
            {"at": at(STORE, "box.save()"), "name": "save", "access": "call"},
            {"at": at(STORE, "box.label"), "name": "label", "access": "write"},
            {"at": at(STORE, "box.name"), "name": "name", "access": "read"},
        ])
    );
    let lambda = record(&all, "shop.store.<module>.<locals>.<lambda>");
    assert_eq!(
        lambda["unresolved"],
        json!([{"at": at(STORE, "o.state"), "name": "state", "access": "read"}])
    );
}

#[test]
fn a_stub_beside_its_module_has_none_of_the_module_s_facts() {
    let p = shop();
    let imports = "from shop.models import Order\n\n\n";
    let stamp = "def stamp(order: Order):\n    order._token = None\n";
    let stub = "def stamp(order: Order) -> None: ...\n";
    p.write("shop/util.py", &format!("{imports}{stamp}"))
        .write("shop/util.pyi", &format!("{imports}{stub}"));
    let all = facts(&p, &[]);
    let of = |path: &str| -> &Value {
        let mut found = (all.iter()).filter(|r| r["fqn"] == "shop.util.stamp" && r["path"] == path);
        found
            .next()
            .unwrap_or_else(|| panic!("no record of stamp in {path}: {all:#?}"))
    };
    assert_eq!(of("shop/util.py")["writes"]["attrs"][0]["attr"], "_token");
    assert_eq!(of("shop/util.pyi")["writes"]["attrs"], json!([]));
}

#[test]
fn the_records_go_to_a_file_and_errors_exit_with_two() {
    let p = shop();
    let (code, stdout, err) = p.heki(&["inspect", "--project"]);
    assert_eq!(code, 0, "{err}");
    let (code, out, err) = p.heki(&["inspect", "--project", "--output", "facts.jsonl", "shop"]);
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert_eq!(p.read("facts.jsonl"), stdout);

    let (code, _, err) = p.heki(&["inspect", "--project", "--output-format", "text"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("`--project` writes JSON Lines, not text"),
        "{err}"
    );

    // A failure is no line of the records, also with `--output-format json`.
    let (code, out, err) = p.heki(&[
        "inspect",
        "--project",
        "--output-format",
        "json",
        "--output",
        "missing/facts.jsonl",
    ]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("cannot write the file"), "{err}");

    // A path that does not exist stops the run before any record.
    let (code, out, err) = p.heki(&["inspect", "--project", "nowhere"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.contains("path `nowhere` does not exist"), "{err}");

    // A file that does not parse is named, and the other files' records are still written.
    p.write("shop/broken.py", "def broken(:\n");
    let (code, out, err) = p.heki(&["inspect", "--project"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("invalid-syntax"), "{err}");
    assert_eq!(records(&out).len(), records(&stdout).len());
}
