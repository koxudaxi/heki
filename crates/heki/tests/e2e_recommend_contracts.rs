//! `heki recommend` (experimental), contract candidates end to end: the `write-owners`,
//! `read-owners`, `call-owners`, and `effect-boundaries` entries it draws from the census, each kept only when
//! a trial of its rules reports nothing, the blocks the kept ones merge into, the class patterns
//! the pattern trial keeps or refuses, their confidence, the sites keeping them at
//! `unresolved = "ignore"`, the candidates the trial rejects, what the configuration already
//! declares, the caps, and that `heki check` with the block applied prints what the section
//! promised.

mod common;

use common::{Project, schema};
use serde_json::{Value, json};

const MODELS: &str = r#"from typing import Protocol


class Order:
    limit = 10

    def __init__(self, oid: int) -> None:
        self.oid = oid
        self.items: list[str] = []
        self.notes: list[str] = []
        self.tags: list[str] = []
        self.status = "new"
        self.kind = "plain"
        self._cache: dict[str, int] = {}
        self._seen = 0
        self._hits = 0
        self._level = 0
        self._debug = False

    def lookup(self, key: str) -> int:
        return self._cache.get(key, 0)

    def hit(self) -> int:
        return self._hits

    def level(self) -> int:
        return self._level


class Cart:
    def __init__(self) -> None:
        self.tags: list[str] = []


class Base:
    def __init__(self) -> None:
        self.x = 0


class Sub(Base):
    pass


def _peek(order: Order) -> int:
    return order._seen


class Named(Protocol):
    status: str
"#;

/// The owner of `Order.items`, `Order.notes`, `Order.tags`, `Cart.tags`, and `Base.x`.
const STORE: &str = r#"from app.models import Base, Cart, Order, Sub


class Store:
    def add_item(self, order: Order, item: str) -> None:
        order.items.append(item)

    def clear(self, order: Order) -> None:
        order.items.clear()

    def note(self, order: Order, text: str) -> None:
        order.notes.append(text)

    def tag(self, order: Order, tag: str) -> None:
        order.tags.append(tag)

    def cart_tag(self, cart: Cart, tag: str) -> None:
        cart.tags.append(tag)

    def close(self, order: Order) -> None:
        order.status = "closed"

    def set_base(self, b: Base) -> None:
        b.x = 1

    def set_sub(self, s: Sub) -> None:
        s.x = 2


def make(oid: int) -> Order:
    order = Order(oid)
    order.kind = "made"
    return order
"#;

const VIEWS: &str = r#"from app.models import Base, Cart, Named, Order, Sub, _peek


def show(order: Order, cart: Cart, b: Base, s: Sub) -> str:
    return f"{order.oid} {order.items} {order.notes} {order.tags} {order.kind} {order.limit} {order._debug} {cart.tags} {b.x} {s.x} {_peek(order)}"


def label(n: Named) -> str:
    return n.status
"#;

const API: &str = r#"from app.models import Base, Cart, Order, Sub


def summary(order: Order, cart: Cart, b: Base, s: Sub) -> list[object]:
    return [order.oid, order.items, order.notes, order.tags, order.status, order.kind, order.limit, cart.tags, b.x, s.x]
"#;

/// A write of `Order.status` outside the store, a helper changing `Order.notes` in place, and
/// accesses of `items` and `_hits` on objects of unknown class.
const ADMIN: &str = r#"from app.models import Order
from app.util import push


def force(order: Order) -> None:
    order.status = "forced"


def sneak(order: Order) -> None:
    push(order.notes, "x")


def refill(o) -> None:
    o.items = []


def peek(o) -> int:
    return o._hits
"#;

const UTIL: &str = "def push(xs: list[str], x: str) -> None:\n    xs.append(x)\n";

/// A subclass of `Order` reading `_level` in a module of its own.
const RUSH: &str = r#"from app.models import Order


class Rush(Order):
    def speed(self) -> int:
        return self._level
"#;

/// A project whose classes keep ownership contracts, and some that do not.
fn owners(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/models.py", MODELS)
        .write("app/store.py", STORE)
        .write("app/views.py", VIEWS)
        .write("app/api.py", API)
        .write("app/admin.py", ADMIN)
        .write("app/util.py", UTIL)
        .write("app/rush.py", RUSH);
    p
}

/// A store owning the attributes of three classes, of which no other class has a name: `Cart`
/// and `Base` (with a subclass) are dataclasses, which declare no `__init__`. `Order` has a
/// writer outside the store, and `tags` is written on an object of unknown class.
fn patterns(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write(
            "app/models.py",
            "from dataclasses import dataclass, field\n\n\nclass Order:\n    \
             def __init__(self, oid: int) -> None:\n        self.oid = oid\n        \
             self.items: list[str] = []\n        self.status = \"new\"\n\n\n@dataclass\n\
             class Cart:\n    tags: list[str] = field(default_factory=list)\n\n\n@dataclass\n\
             class Base:\n    x: int = 0\n\n\nclass Sub(Base):\n    pass\n",
        )
        .write(
            "app/store.py",
            "from app.models import Base, Cart, Order, Sub\n\n\nclass Store:\n    \
             def add_item(self, order: Order, item: str) -> None:\n        \
             order.items.append(item)\n\n    \
             def cart_tag(self, cart: Cart, tag: str) -> None:\n        \
             cart.tags.append(tag)\n\n    def close(self, order: Order) -> None:\n        \
             order.status = \"closed\"\n\n    def set_base(self, b: Base) -> None:\n        \
             b.x = 1\n\n    def set_sub(self, s: Sub) -> None:\n        s.x = 2\n",
        )
        .write(
            "app/views.py",
            "from app.models import Base, Cart, Order, Sub\n\n\n\
             def show(order: Order, cart: Cart, b: Base, s: Sub) -> str:\n    \
             return f\"{order.oid} {order.items} {order.status} {cart.tags} {b.x} {s.x}\"\n",
        )
        .write(
            "app/api.py",
            "from app.models import Base, Cart, Order, Sub\n\n\n\
             def summary(order: Order, cart: Cart, b: Base, s: Sub) -> list[object]:\n    \
             return [order.oid, order.items, order.status, cart.tags, b.x, s.x]\n",
        )
        .write(
            "app/admin.py",
            "from app.models import Order\n\n\ndef force(order: Order) -> None:\n    \
             order.status = \"forced\"\n\n\ndef retag(o) -> None:\n    o.tags = []\n",
        );
    p
}

/// A package with an `__init__.py`, a namespace package, a pure module, a module calling a
/// library name the catalog lacks, one reaching `requests.get`, and tests.
fn layers(name: &str) -> Project {
    let p = Project::new(name);
    p.write("app/__init__.py", "")
        .write("app/domain/__init__.py", "def rate() -> int:\n    return 3\n")
        .write(
            "app/domain/rules.py",
            "from app.domain import rate\n\n\ndef apply(x: int) -> int:\n    return x * rate()\n\n\n\
             def check(x: int) -> bool:\n    return apply(x) > 0\n",
        )
        .write(
            "app/pricing.py",
            "def subtotal(prices: list[int]) -> int:\n    return sum(prices)\n\n\n\
             def tax(amount: int) -> int:\n    return amount // 10\n\n\n\
             def total(prices: list[int]) -> int:\n    return subtotal(prices) + tax(subtotal(prices))\n",
        )
        .write(
            "app/payments.py",
            "import stripe\n\n\ndef charge(amount: int) -> None:\n    stripe.Charge.create(amount=amount)\n\n\n\
             def refund(amount: int) -> None:\n    charge(-amount)\n\n\n\
             def fee(amount: int) -> int:\n    return amount // 100\n",
        )
        .write(
            "app/http.py",
            "import requests\n\nfrom app.pricing import total\n\n\n\
             def fetch(url: str) -> str:\n    return requests.get(url, timeout=5).text\n\n\n\
             def post(url: str) -> str:\n    return fetch(url)\n\n\n\
             def priced(url: str) -> int:\n    return total([len(fetch(url))])\n",
        )
        .write(
            "lib/a.py",
            "def one() -> int:\n    return 1\n\n\ndef two() -> int:\n    return 2\n",
        )
        .write("lib/b.py", "def three() -> int:\n    return 3\n")
        .write(
            "app/server.py",
            "from app.domain.rules import check\nfrom app.payments import fee\nfrom app.pricing import total\n\
             from lib.a import one\nfrom lib.b import three\n\n\n\
             async def serve(x: int) -> int:\n    return total([x]) + fee(x) + one() + three() + int(check(x))\n",
        )
        .write(
            "tests/test_pricing.py",
            "from app.pricing import total\n\n\ndef test_total() -> None:\n    assert total([1]) == 1\n\n\n\
             def test_more() -> None:\n    assert total([2]) == 2\n\n\n\
             def test_none() -> None:\n    assert total([]) == 0\n",
        );
    p
}

/// `heki recommend --output-format json <args>`, which must follow the published schema.
fn recommend_json(p: &Project, args: &[&str]) -> Value {
    let mut all = vec!["recommend", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, out, err) = p.heki(&all);
    assert_eq!(code, 0, "{err}");
    let report: Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    let (_, schema_text, _) = p.heki(&["recommend", "--output-format-json-schema"]);
    let published: Value = serde_json::from_str(&schema_text).unwrap();
    let errors = schema::errors(&published, &report);
    assert!(errors.is_empty(), "{errors:#?}\n{report:#}");
    report
}

/// The diagnostics `heki check --output-format json <args>` prints, of a run that checked every
/// file (exit code 0 or 1, not 2).
fn checked(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["check", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, out, err) = p.heki(&all);
    assert!(code == 0 || code == 1, "exit code {code}: {err}");
    serde_json::from_str::<Vec<Value>>(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"))
}

/// `(kind, targets, confidence, unresolved)` of each block the configuration block declares.
fn kept(report: &Value) -> Vec<(String, Vec<String>, String, Value)> {
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    report["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                text(&c["kind"]),
                c["targets"].as_array().unwrap().iter().map(text).collect(),
                text(&c["confidence"]),
                c["entry"]["unresolved"].clone(),
            )
        })
        .collect()
}

/// What every block of the report is about, its targets or the packages and modules of its
/// scopes, and the targets its kept class patterns stand for.
fn targets(report: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for c in report["contracts"].as_array().unwrap() {
        for t in c["targets"].as_array().unwrap() {
            out.push(t.as_str().unwrap().to_owned());
        }
        for p in c["patterns"].as_array().unwrap() {
            if p["kept"] == true {
                for t in p["replaces"].as_array().unwrap() {
                    out.push(t.as_str().unwrap().to_owned());
                }
            }
        }
    }
    out
}

/// The block of `kind` about `target`, or whose kept class pattern stands for it.
fn candidate<'r>(report: &'r Value, kind: &str, target: &str) -> &'r Value {
    report["contracts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| {
            c["kind"] == kind
                && (c["targets"].as_array().unwrap().contains(&json!(target))
                    || c["patterns"].as_array().unwrap().iter().any(|p| {
                        p["kept"] == true
                            && p["replaces"].as_array().unwrap().contains(&json!(target))
                    }))
        })
        .unwrap_or_else(|| panic!("no {kind} {target}: {report:#}"))
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|t| (*t).to_owned()).collect()
}

/// The text of the contract candidates section.
fn section(out: &str) -> &str {
    let start = out
        .find("\nRules the code already follows (contract candidates)\n")
        .unwrap();
    let rest = &out[start + 1..];
    &rest[..rest.find("\n\n").unwrap_or(rest.len())]
}

fn s(text: &str) -> String {
    text.to_owned()
}

#[test]
fn ownership_candidates_follow_the_census_and_the_trial() {
    let p = owners("recommend_contract_owners");
    let report = recommend_json(&p, &["--ignore", "EFF201", "--all"]);
    let report_unresolved = Value::Null;
    let ignore_unresolved = json!("ignore");
    // Candidates with the same allowances are one block whatever their confidence, as medium as
    // the least of them; `Sub.x` is left out, the target on `Base` covers its subclasses. Every
    // attribute of `Base` and `Cart` is the store's: a class pattern stands for their targets.
    assert_eq!(
        kept(&report),
        [
            (
                s("write-owners"),
                strings(&[
                    "app.models.Base.*",
                    "app.models.Cart.*",
                    "app.models.Order.items",
                    "app.models.Order.tags"
                ]),
                s("medium"),
                ignore_unresolved.clone()
            ),
            (
                s("write-owners"),
                strings(&["app.models.Order.kind", "app.models.Order.oid"]),
                s("high"),
                report_unresolved.clone()
            ),
            (
                s("read-owners"),
                strings(&["app.models.Order._cache", "app.models.Order._hits"]),
                s("medium"),
                ignore_unresolved.clone()
            ),
            (
                s("read-owners"),
                strings(&["app.models.Order._level"]),
                s("high"),
                report_unresolved.clone()
            ),
            (
                s("read-owners"),
                strings(&["app.models.Order._seen"]),
                s("high"),
                report_unresolved
            ),
        ],
        "{report:#}"
    );
    let items = candidate(&report, "write-owners", "app.models.Order.items");
    // Each table says what its contract keeps and how a crossing keeps it, and fails the run.
    assert_eq!(
        items["entry"],
        json!({"name": "attributes written by app.store.Store.* and through their own receiver",
               "targets": ["app.models.Base.*", "app.models.Cart.*", "app.models.Order.items",
                           "app.models.Order.tags"],
               "allowed-writers": ["app.store.Store.*"],
               "message": "only the functions of `app.store.Store.*` and methods through their \
                           own receiver change these attributes after their object is \
                           constructed: change them there, or ask a maintainer to change this \
                           contract",
               "unresolved": "ignore", "own-receiver": "allow"})
    );
    assert_eq!(items["candidates"], json!(4));
    // `Order` and `Cart` both have the public `tags`, a name other code may be meant to use:
    // the block is medium whatever its trial.
    assert_eq!(
        (
            &items["shared_names"],
            &items["caveats"][1],
            &items["patterns"][1]["pattern"]
        ),
        (
            &json!(["tags"]),
            &json!(
                "tags is public, and other classes of the project have it too: such a name is \
                 often one of a protocol or of an API other code uses, so the table wants a review"
            ),
            &json!("app.models.Cart.*")
        )
    );
    assert_eq!(
        items["evidence"],
        json!({
            "functions": {"count": 6, "items": ["app.store.Store.add_item", "app.store.Store.cart_tag",
                                                "app.store.Store.clear", "app.store.Store.set_base",
                                                "app.store.Store.set_sub", "app.store.Store.tag"],
                          "truncated": false},
            "modules": {"count": 1, "items": ["app.store"], "truncated": false},
            "audience": {"count": 2, "items": ["app.api", "app.views"], "truncated": false},
            "in_place": true,
            "unseen": {"count": 0, "items": [], "truncated": false},
        })
    );
    // `items` and `tags` are one block, and a block has one trial: it carries the access of
    // `items` below.
    assert_eq!(items["trial"]["reports"], json!({"MUT201": 0, "MUT205": 1}));
    // An access of `items` on an object of unknown class: only `Order` has the name.
    let tags = candidate(&report, "write-owners", "app.models.Order.tags");
    assert_eq!(tags["trial"]["reports"], json!({"MUT201": 0, "MUT205": 1}));
    assert_eq!(
        (
            &tags["trial"]["examples"][0]["path"],
            &tags["trial"]["examples"][0]["line"]
        ),
        (&json!("app/admin.py"), &json!(14))
    );
    let level = candidate(&report, "read-owners", "app.models.Order._level");
    assert_eq!(
        level["entry"],
        json!({"name": "Order._level readers", "targets": ["app.models.Order._level"],
               "allowed-readers": ["app.models.Order.*"],
               "message": "only the functions of `app.models.Order.*` and methods through their \
                           own receiver read these attributes: read them there, or ask a \
                           maintainer to change this contract",
               "own-receiver": "allow"})
    );
    assert_eq!(
        level["evidence"]["functions"]["items"],
        json!(["app.models.Order.level", "app.rush.Rush.speed"])
    );
    assert_eq!(
        candidate(&report, "write-owners", "app.models.Order.oid")["entry"],
        json!({"name": "attributes written only while constructed",
               "targets": ["app.models.Order.kind", "app.models.Order.oid"],
               "message": "these attributes are set only while their object is constructed: \
                           pass the value when it is constructed, or ask a maintainer to change \
                           this contract"})
    );
    // A table allowing no writer gathers names other code may set by design: it is not ready to
    // enable as it is, whatever its confidence. A high table of any other shape is.
    let constructed = candidate(&report, "write-owners", "app.models.Order.oid");
    assert_eq!(
        [
            (&constructed["confidence"], &constructed["ready"]),
            (&level["confidence"], &level["ready"]),
            (&items["confidence"], &items["ready"]),
        ],
        [
            (&json!("high"), &json!(false)),
            (&json!("high"), &json!(true)),
            (&json!("medium"), &json!(false)),
        ]
    );
    let seen = &candidate(&report, "read-owners", "app.models.Order._seen")["entry"];
    assert_eq!(
        (&seen["allowed-readers"], &seen["message"]),
        (
            &json!(["app.models"]),
            &json!(
                "only the functions of `app.models` read these attributes: read them there, \
                 or ask a maintainer to change this contract"
            )
        )
    );
    // A helper in another module changing `notes`: the census does not see it, the trial does.
    let rejected: Vec<(&Value, &Value, &Value, &Value)> = report["rejected_contracts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                &r["target"],
                &r["run"],
                &r["trial"]["examples"][0]["rule"],
                &r["trial"]["examples"][0]["path"],
            )
        })
        .collect();
    assert_eq!(
        rejected,
        [(
            &json!("app.models.Order.notes"),
            &json!("contract-trial"),
            &json!("MUT201"),
            &json!("app/admin.py")
        )]
    );
    // `Order.status` is written in two modules; `Named.status` is a protocol's; `Order.limit` is
    // never written, only read; `Order._debug` is read in another module.
    assert!(
        targets(&report).iter().all(|target| {
            ![".status", ".limit", "._debug"]
                .iter()
                .any(|attr| target.ends_with(attr))
        }),
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201", "--all"]);
    let text = section(&out);
    for line in [
        "  write-owners  app.models.Base.*, app.models.Cart.*, app.models.Order.items, ... (4 in \
         all)  medium\n    written by 6 function(s), all in app.store (Store.add_item, \
         Store.cart_tag, Store.clear, ...), changed in place; read in 2 other module(s)\n    \
         tags is public, and other classes of the project have it too: such a name is often one \
         of a protocol or of an API other code uses, so the table wants a review\n",
        "    trial: MUT201 0, MUT205 1 (sites below), so unresolved = \"ignore\"\n",
        "  write-owners  app.models.Order.kind, app.models.Order.oid  high\n    written only \
         while their objects are constructed; read in 2 other module(s)\n",
        "  read-owners  app.models.Order._cache, app.models.Order._hits  medium\n    read by 2 \
         function(s), all in app.models (Order.hit, Order.lookup); their classes are used in 4 \
         other module(s)\n",
        "    trial: MUT203 0, MUT206 1 (sites below), so unresolved = \"ignore\"\n",
        "  read-owners  app.models.Order._level  high\n    read by 2 function(s), outside \
         app.models.Order only through their own receiver (app.models.Order.level, \
         app.rush.Rush.speed); the class is used in 4 other module(s)\n",
        "  Rejected: write-owners app.models.Order.notes (MUT201 1, MUT205 0): MUT201 at \
         app/admin.py:10\n",
    ] {
        assert!(text.contains(line), "{line}\nin\n{text}");
    }
    assert!(
        text.ends_with(
            "  For every block, accesses inside code heki cannot follow (unresolved calls, \
             libraries without a catalog) are not seen."
        ),
        "{text}"
    );
    // The block declares the blocks shown.
    let block = report["config_toml"].as_str().unwrap();
    assert!(
        block.contains(
            "[[tool.heki.write-owners]]\nname = \"attributes written by app.store.Store.* and \
             through their own receiver\"\n\
             targets = [\"app.models.Base.*\", \"app.models.Cart.*\", \"app.models.Order.items\", \
             \"app.models.Order.tags\"]\n\
             allowed-writers = [\"app.store.Store.*\"]\nmessage = \"only the functions of \
             `app.store.Store.*` and methods through their own receiver change these attributes \
             after their object is constructed: change them there, or ask a maintainer to change \
             this contract\"\nunresolved = \"ignore\"  # 1 write on an object of unknown class \
             (MUT205): app/admin.py:14\nown-receiver = \"allow\"  # with app.models.Base.*, \
             app.models.Cart.*, a method writing its own attributes through self stays allowed\n"
        ),
        "{block}"
    );
    // The other tables say why they set the keys too: the read of unknown class, the method
    // reading the target through its own receiver outside the module.
    for line in [
        "\nunresolved = \"ignore\"  # 1 read on an object of unknown class (MUT206): \
         app/admin.py:18\n",
        "\nown-receiver = \"allow\"  # app.rush.Rush.speed reads them through self\n",
    ] {
        assert!(block.contains(line), "{line}{block}");
    }
}

#[test]
fn a_class_pattern_is_kept_only_after_its_trial() {
    let p = patterns("recommend_contract_patterns");
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "contract-trial"},
               {"label": "pattern-trial"}, {"label": "verification"}])
    );
    let tried = |target: &str| candidate(&report, "write-owners", target)["patterns"].clone();
    // The store writes every attribute of `Cart`: the pattern trial reports no write outside
    // it, and the block reports no access of unknown class, so the pattern replaces the target.
    let of_cart = tried("app.models.Cart.tags");
    let cart = (of_cart.as_array().unwrap().iter())
        .find(|p| p["pattern"] == "app.models.Cart.*")
        .unwrap();
    assert_eq!(
        (
            &cart["pattern"],
            &cart["replaces"],
            &cart["kept"],
            &cart["trial"]["reports"]
        ),
        (
            &json!("app.models.Cart.*"),
            &json!(["app.models.Cart.tags"]),
            &json!(true),
            &json!({"MUT201": 0, "MUT205": 1})
        )
    );
    // On an object of unknown class `Base.*` names only the names `Base` has: the untyped write
    // of `tags` is no write of it, so its trial reports nothing and the pattern is kept.
    let base = &tried("app.models.Base.x")[0];
    assert_eq!(
        (&base["pattern"], &base["kept"], &base["trial"]["reports"]),
        (
            &json!("app.models.Base.*"),
            &json!(true),
            &json!({"MUT201": 0, "MUT205": 0})
        )
    );
    // `Order` has a writer the store's block does not allow (`force`): no pattern is tried for
    // it, and the block keeps its target.
    let block = candidate(&report, "write-owners", "app.models.Order.items");
    let tried_patterns: Vec<&Value> = (block["patterns"].as_array().unwrap().iter())
        .map(|p| &p["pattern"])
        .collect();
    assert_eq!(
        (&block["targets"], tried_patterns),
        (
            &json!([
                "app.models.Base.*",
                "app.models.Cart.*",
                "app.models.Order.items"
            ]),
            vec![&json!("app.models.Base.*"), &json!("app.models.Cart.*")]
        )
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    let text = section(&out);
    for line in [
        "    app.models.Cart.* names every attribute of the class and its subclasses, also those \
         added later, in place of app.models.Cart.tags\n",
        "    app.models.Base.* names every attribute of the class and its subclasses, also those \
         added later, in place of app.models.Base.x\n",
    ] {
        assert!(text.contains(line), "{line}\nin\n{text}");
    }
    // With the block, an attribute the store does not write that the code adds later is a
    // report of the pattern.
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    );
    let contract_reports = |p: &Project| -> Vec<(String, u64)> {
        checked(p, &[])
            .iter()
            .filter(|d| ["MUT201", "MUT203"].contains(&d["rule_code"].as_str().unwrap()))
            .map(|d| {
                (
                    d["path"].as_str().unwrap().to_owned(),
                    d["line"].as_u64().unwrap(),
                )
            })
            .collect()
    };
    assert_eq!(contract_reports(&p), []);
    p.write(
        "app/later.py",
        "from app.models import Cart\n\n\ndef mark(cart: Cart) -> None:\n    cart.seen = True\n",
    );
    assert_eq!(contract_reports(&p), [("app/later.py".to_owned(), 5)]);
}

/// The store writes `Cart.tags`, and `Cart` has another name, `note`, which a function writes on
/// an object of unknown class: no class outside `Cart` has the name, so the block of `tags`
/// (`unresolved = "unique"`) counts that write against `Cart.*`. The pattern is refused, and the
/// block lists its target.
#[test]
fn a_class_pattern_whose_trial_reports_an_access_of_unknown_class_is_refused() {
    let p = Project::new("recommend_contract_pattern_refused");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/models.py",
            "from dataclasses import dataclass, field\n\n\n@dataclass\nclass Cart:\n    \
             tags: list[str] = field(default_factory=list)\n    note: str = \"\"\n",
        )
        .write(
            "app/store.py",
            "from app.models import Cart\n\n\nclass Store:\n    \
             def cart_tag(self, cart: Cart, tag: str) -> None:\n        cart.tags.append(tag)\n",
        )
        .write(
            "app/views.py",
            "from app.models import Cart\n\n\ndef show(cart: Cart) -> str:\n    \
             return f\"{cart.tags} {cart.note}\"\n",
        )
        .write(
            "app/api.py",
            "from app.models import Cart\n\n\ndef summary(cart: Cart) -> list[object]:\n    \
             return [cart.tags, cart.note]\n\n\ndef renote(o) -> None:\n    o.note = \"x\"\n",
        );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let block = candidate(&report, "write-owners", "app.models.Cart.tags");
    let pattern = &block["patterns"][0];
    assert_eq!(
        (
            &block["targets"],
            &pattern["pattern"],
            &pattern["kept"],
            &pattern["trial"]["reports"]
        ),
        (
            &json!(["app.models.Cart.tags"]),
            &json!("app.models.Cart.*"),
            &json!(false),
            &json!({"MUT201": 0, "MUT205": 1})
        )
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    let line = "    app.models.Cart.* was tried in place of app.models.Cart.tags (MUT201 0, MUT205 \
                1): MUT205 at app/api.py:9, so the block lists the targets\n";
    assert!(section(&out).contains(line), "{line}\nin\n{out}");
}

#[test]
fn a_class_pattern_leaves_an_effect_boundary_its_scopes() {
    let p = patterns("recommend_contract_pattern_and_boundary");
    p.write(
        "lib/a.py",
        "def one() -> int:\n    return 1\n\n\ndef two() -> int:\n    return 2\n",
    )
    .write("lib/b.py", "def three() -> int:\n    return 3\n")
    .write(
        "app/serve.py",
        "from lib.a import one\n\n\nasync def serve() -> int:\n    return one()\n",
    );
    let report = recommend_json(&p, &["--all"]);
    let scopes = scopes_of(&report, "lib");
    assert_eq!(scopes, ["lib.*"], "{report:#}");
    let block = report["config_toml"].as_str().unwrap();
    assert!(block.contains("app.models.Cart.*"), "{block}");
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    );
    let forbidden = |p: &Project| -> Vec<String> {
        checked(p, &[])
            .iter()
            .filter(|d| d["rule_code"] == "EFF201")
            .map(|d| d["path"].as_str().unwrap().to_owned())
            .filter(|path| path.starts_with("lib/"))
            .collect()
    };
    assert_eq!(forbidden(&p), Vec::<String>::new());
    p.write(
        "lib/b.py",
        "import time\n\n\nasync def three() -> None:\n    time.sleep(1)\n",
    );
    assert_eq!(forbidden(&p), ["lib/b.py"]);
}

#[test]
fn a_private_pattern_leaves_dunder_names_out() {
    let p = Project::new("recommend_private_pattern_dunders");
    p.write("app/__init__.py", "")
        .write(
            "app/feed.py",
            "class Feed:\n    def __init__(self) -> None:\n        self._items: list[str] = []\n        \
             self._cursor = 0\n\n    def __iter__(self):\n        \
             return iter(self._items[self._cursor :])\n\n    def __len__(self) -> int:\n        \
             return len(self._items) - self._cursor\n",
        )
        .write(
            "app/a.py",
            "from app.feed import Feed\n\n\ndef first() -> list[str]:\n    return list(Feed())\n",
        )
        .write(
            "app/b.py",
            "from app.feed import Feed\n\n\ndef count() -> int:\n    return len(Feed())\n",
        )
        // A protocol method read on an object of unknown class.
        .write(
            "app/size.py",
            "def size(o) -> int:\n    if hasattr(o, \"__len__\"):\n        return o.__len__()\n    \
             return 0\n",
        );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    // The private names are an `_` and a character other than `_` first: `__len__` is no name
    // the pattern names, so the read in `size` is no report of its trial.
    let feed = candidate(&report, "read-owners", "app.feed.Feed._items");
    assert_eq!(
        (
            &feed["targets"],
            &feed["confidence"],
            &feed["ready"],
            &feed["patterns"][0]["trial"]["reports"]
        ),
        (
            &json!(["app.feed.Feed._[!_]*"]),
            &json!("high"),
            &json!(true),
            &json!({"MUT203": 0, "MUT206": 0})
        )
    );
    // With the table, a read of a private name of `Feed` on an object of unknown class elsewhere
    // is a report, and the protocol method is not.
    p.write(
        "pyproject.toml",
        &applied(
            "[project]\nname = \"t\"\n",
            report["config_toml"].as_str().unwrap(),
        ),
    )
    .write("app/peek.py", "def peek(o) -> int:\n    return o._cursor\n");
    let reports: Vec<(String, String)> = (checked(&p, &[]).iter())
        .filter(|d| ["MUT203", "MUT206"].contains(&d["rule_code"].as_str().unwrap()))
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["path"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(reports, [(s("MUT206"), s("app/peek.py"))]);
}

#[test]
fn a_class_that_may_have_any_member_gets_a_pattern() {
    let p = Project::new("recommend_open_class_pattern");
    // `load` writes names computed at run time on the object: an instance of `Live` may have
    // any private name, `_cookies` below included.
    p.write("app/__init__.py", "")
        .write(
            "app/live.py",
            "class Live:\n    def __init__(self) -> None:\n        self._token = 1\n\n    \
             def ping(self) -> int:\n        return self._token\n\n    \
             def load(self, data: dict[str, int]) -> None:\n        \
             for key, value in data.items():\n            setattr(self, key, value)\n",
        )
        .write(
            "app/a.py",
            "from app.live import Live\n\n\ndef make() -> int:\n    return Live().ping()\n",
        )
        .write(
            "app/b.py",
            "from app.live import Live\n\n\ndef again() -> int:\n    return Live().ping()\n",
        )
        .write(
            "app/c.py",
            "def other(obj) -> object:\n    return obj._cookies\n",
        );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let live = candidate(&report, "read-owners", "app.live.Live._token");
    assert_eq!(
        (
            &live["targets"],
            &live["ready"],
            &live["patterns"][0]["kept"]
        ),
        (&json!(["app.live.Live._[!_]*"]), &json!(true), &json!(true)),
        "{report:#}"
    );
    // With the table, the read of `_cookies` on an object of unknown class is no report: the
    // class does not have the name, it may only hold it. A caller handing `other` an instance
    // of `Live` makes it one.
    p.write(
        "pyproject.toml",
        &applied(
            "[project]\nname = \"t\"\n",
            report["config_toml"].as_str().unwrap(),
        ),
    );
    let unresolved = |p: &Project| -> Vec<(String, String)> {
        (checked(p, &[]).iter())
            .filter(|d| ["MUT203", "MUT206"].contains(&d["rule_code"].as_str().unwrap()))
            .map(|d| {
                (
                    d["rule_code"].as_str().unwrap().to_owned(),
                    d["path"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(unresolved(&p), []);
    p.write(
        "app/d.py",
        "from app.c import other\nfrom app.live import Live\n\n\n\
         def run() -> object:\n    return other(Live())\n",
    );
    assert_eq!(unresolved(&p), [(s("MUT206"), s("app/c.py"))]);
}

#[test]
fn a_private_name_other_classes_have_leaves_its_table_ready() {
    let p = Project::new("recommend_shared_names");
    let uses = "from app.cart import Cart\nfrom app.meter import Meter\nfrom app.order import Order\n\n\n\
                def total() -> int:\n    return Cart().total() + Order().due() + Meter().ticks()\n";
    p.write("app/__init__.py", "")
        .write(
            "app/cart.py",
            "class Cart:\n    def __init__(self) -> None:\n        self._total = 0\n        \
             self._lines: list[str] = []\n\n    def total(self) -> int:\n        \
             return self._total + len(self._lines)\n",
        )
        .write(
            "app/order.py",
            "class Order:\n    def __init__(self) -> None:\n        self._total = 0\n\n    \
             def due(self) -> int:\n        return self._total\n",
        )
        .write(
            "app/meter.py",
            "class Meter:\n    def __init__(self) -> None:\n        self._ticks = 0\n\n    \
             def ticks(self) -> int:\n        return self._ticks\n",
        )
        .write("app/a.py", uses)
        .write("app/b.py", uses);
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let blocks: Vec<(Value, Value, Value, Value, Value)> = (report["contracts"].as_array())
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["targets"].clone(),
                c["confidence"].clone(),
                c["ready"].clone(),
                c["entry"]["unresolved"].clone(),
                c["shared_names"].clone(),
            )
        })
        .collect();
    // `Cart` and `Order` both have `_total`: a read of it on an object of unknown class may be
    // either's, which `unresolved = "unique"` leaves to the callers. A private name is the state
    // of each class, so their tables stay ready and list the name. Each class gets a pattern.
    assert_eq!(
        blocks,
        [
            (
                json!(["app.cart.Cart._[!_]*"]),
                json!("high"),
                json!(true),
                Value::Null,
                json!(["_total"])
            ),
            (
                json!(["app.meter.Meter._[!_]*"]),
                json!("high"),
                json!(true),
                Value::Null,
                json!([])
            ),
            (
                json!(["app.order.Order._[!_]*"]),
                json!("high"),
                json!(true),
                Value::Null,
                json!(["_total"])
            ),
        ],
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    let line = "  read-owners  app.order.Order._[!_]*  high\n    read by 1 function(s), all in \
                app.order (Order.due); the class is used in 2 other module(s)\n    other classes \
                of the project have _total too: an access of it on an object of unknown class is \
                reported only where a caller passes an instance of the targets' classes\n";
    assert!(section(&out).contains(line), "{out}");
    // With the tables, a read of `_total` on an object of unknown class is no report, but for a
    // caller handing it an instance of `Cart`.
    p.write(
        "pyproject.toml",
        &applied(
            "[project]\nname = \"t\"\n",
            report["config_toml"].as_str().unwrap(),
        ),
    )
    .write("app/peek.py", "def peek(o) -> int:\n    return o._total\n");
    let reports = |p: &Project| -> Vec<(String, String)> {
        (checked(p, &[]).iter())
            .filter(|d| ["MUT203", "MUT206"].contains(&d["rule_code"].as_str().unwrap()))
            .map(|d| {
                (
                    d["rule_code"].as_str().unwrap().to_owned(),
                    d["path"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(reports(&p), []);
    p.write(
        "app/look.py",
        "from app.cart import Cart\nfrom app.peek import peek\n\n\n\
         def look() -> int:\n    return peek(Cart())\n",
    );
    assert_eq!(reports(&p), [(s("MUT206"), s("app/peek.py"))]);
    // Past three names, the caveat counts the rest.
    let q = Project::new("recommend_shared_names_counted");
    let class = |name: &str, method: &str| {
        format!(
            "class {name}:\n    def __init__(self) -> None:\n        self._total = 0\n        \
             self._lines = 0\n        self._tax = 0\n        self._fee = 0\n\n    \
             def {method}(self) -> int:\n        \
             return self._total + self._lines + self._tax + self._fee\n"
        )
    };
    let uses = "from app.cart import Cart\nfrom app.order import Order\n\n\n\
                def total() -> int:\n    return Cart().total() + Order().due()\n";
    q.write("app/__init__.py", "")
        .write("app/cart.py", &class("Cart", "total"))
        .write("app/order.py", &class("Order", "due"))
        .write("app/a.py", uses)
        .write("app/b.py", uses);
    let (_, out, _) = q.heki(&["recommend", "--ignore", "EFF201"]);
    let line = "    other classes of the project have _fee, _lines, _tax and 1 more too: an access of \
                one of them on an object of unknown class is reported only where a caller passes an \
                instance of the targets' classes\n";
    assert_eq!(section(&out).matches(line).count(), 2, "{out}");
}

#[test]
fn targets_whose_names_no_other_class_has_together_keep_their_table_medium() {
    let p = Project::new("recommend_shared_names_together");
    let uses = "from app.caches import Bar, Foo, bar_size, foo_size\n\n\n\
                def size() -> int:\n    return foo_size(Foo()) + bar_size(Bar())\n";
    p.write("app/__init__.py", "")
        .write(
            "app/caches.py",
            "class Foo:\n    def __init__(self) -> None:\n        self._cache: list[int] = []\n\n\n\
             class Bar:\n    def __init__(self) -> None:\n        self._cache: list[int] = []\n\n\n\
             def foo_size(f: Foo) -> int:\n    return len(f._cache)\n\n\n\
             def bar_size(b: Bar) -> int:\n    return len(b._cache)\n",
        )
        .write("app/a.py", uses)
        .write("app/b.py", uses)
        .write(
            "app/peek.py",
            "def peek(o) -> int:\n    return len(o._cache)\n\n\ndef poke(o) -> int:\n    \
             return len(o._cache)\n",
        );
    // Alone, each table leaves the reads in `peek` and `poke` to the callers, as the other class
    // has `_cache` too. In one table no class outside the targets has it, so the table reports
    // the reads: the block is of medium confidence and sets `unresolved = "ignore"`.
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let blocks: Vec<&Value> = (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == "read-owners")
        .collect();
    assert_eq!(blocks.len(), 1, "{report:#}");
    assert_eq!(
        json!([
            blocks[0]["targets"],
            blocks[0]["confidence"],
            blocks[0]["ready"],
            blocks[0]["entry"]["unresolved"],
            blocks[0]["caveats"][0]
        ]),
        json!([
            ["app.caches.Bar._[!_]*", "app.caches.Foo._[!_]*"],
            "medium",
            false,
            "ignore",
            "in one table its targets make MUT206 report 2 access(es) on objects of unknown \
             class, first at app/peek.py:2: no class outside the targets has the name, so the \
             entry sets unresolved = \"ignore\""
        ]),
        "{report:#}"
    );
    let block = report["config_toml"].as_str().unwrap();
    assert!(
        block.contains(
            "\nunresolved = \"ignore\"  # 2 reads on objects of unknown class (MUT206), first \
             at app/peek.py:2\n"
        ),
        "{block}"
    );
    // The block as recommend writes it reports nothing on the code as it is.
    p.write(
        "pyproject.toml",
        &applied(
            "[project]\nname = \"t\"\n",
            report["config_toml"].as_str().unwrap(),
        ),
    );
    assert_eq!(checked(&p, &[]), Vec::<Value>::new());
}

#[test]
fn blocks_past_the_first_three_of_a_kind_are_counted() {
    let p = owners("recommend_contract_blocks_shown");
    // A class used in two modules, its private attribute read by its own method: a fourth block,
    // its allowance not the `Order` blocks'.
    p.write(
        "app/meter.py",
        "class Meter:\n    def __init__(self) -> None:\n        self._ticks = 0\n\n\
         \x20   def ticks(self) -> int:\n        return self._ticks\n",
    );
    for m in ["first", "second"] {
        p.write(
            &format!("app/{m}.py"),
            "from app.meter import Meter\n\n\ndef make() -> int:\n    return Meter().ticks()\n",
        );
    }
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    // Four `read-owners` blocks: the first three by rank are shown and declared.
    let reads: Vec<Vec<String>> = (kept(&report).into_iter())
        .filter(|(kind, _, _, _)| kind == "read-owners")
        .map(|(_, targets, _, _)| targets)
        .collect();
    assert_eq!(
        reads,
        [
            strings(&["app.models.Order._cache", "app.models.Order._hits"]),
            strings(&["app.models.Order._level"]),
            strings(&["app.models.Order._seen"]),
        ]
    );
    assert_eq!(
        report["contracts_not_shown"],
        json!([{"kind": "read-owners", "blocks": 1, "candidates": 1}])
    );
    assert_eq!(report["config"]["read-owners"].as_array().unwrap().len(), 3);
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    let text = section(&out);
    assert!(
        text.contains(
            "  Not shown: 1 more read-owners block(s) of 1 candidate(s); heki recommend --all \
             shows every block\n"
        ) && !out.contains("Meter._ticks"),
        "{out}"
    );
    // `--all` shows and declares every one.
    let all = recommend_json(&p, &["--ignore", "EFF201", "--all"]);
    assert_eq!(all["contracts_not_shown"], json!([]));
    assert_eq!(all["config"]["read-owners"].as_array().unwrap().len(), 4);
}

#[test]
fn a_class_of_a_test_module_gets_no_candidate_and_the_same_class_elsewhere_does() {
    let p = owners("recommend_contracts_test_module_class");
    let class = "class Probe:\n    def __init__(self) -> None:\n        self.log: list[str] = []\n\n\n\
                 def record(p: Probe, x: str) -> None:\n    p.log.append(x)\n";
    let reader = |module: &str, name: &str| {
        format!(
            "from {module} import Probe\n\n\ndef {name}(p: Probe) -> list[str]:\n    return p.log\n"
        )
    };
    p.write("tests/__init__.py", "")
        .write("tests/conftest.py", class)
        .write("tests/test_a.py", &reader("tests.conftest", "a"))
        .write("tests/test_b.py", &reader("tests.conftest", "b"))
        .write("app/probe.py", class)
        .write("app/use_a.py", &reader("app.probe", "a"))
        .write("app/use_b.py", &reader("app.probe", "b"));
    let report = recommend_json(&p, &["--all"]);
    let targets = targets(&report);
    assert!(targets.contains(&s("app.probe.Probe.log")), "{targets:?}");
    assert!(
        !targets.iter().any(|t| t.starts_with("tests.")),
        "{targets:?}"
    );
}

#[test]
fn each_site_keeping_blocks_at_unresolved_ignore_is_listed_once() {
    let p = owners("recommend_contracts_blockers");
    p.write(
        "app/reset.py",
        "def a(o) -> None:\n    o.items = []\n\n\ndef b(o) -> None:\n    o.items = []\n\n\n\
         def c(o) -> None:\n    o.items = []\n\n\ndef d(o) -> None:\n    o.items = []\n\n\n\
         def e(o) -> None:\n    o.items = []\n",
    );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    // Each write of `items` on an object of unknown class is one site of the `Order.items`
    // candidate; `o._hits` is a read of the `Order._hits` one. Sites holding back as many
    // candidates come by path and line.
    let blocker = |path: &str, line: u32, rule: &str, function: &str, candidates: usize| {
        json!({"rule": rule, "path": path, "line": line, "function": function,
               "candidates": candidates, "blocks": 1})
    };
    let listed: Vec<Value> = (report["contract_blockers"]["items"]
        .as_array()
        .unwrap()
        .iter())
    .map(|b| {
        let mut b = b.clone();
        b.as_object_mut().unwrap().remove("message");
        b
    })
    .collect();
    assert_eq!(
        listed,
        [
            blocker("app/admin.py", 14, "MUT205", "refill", 1),
            blocker("app/admin.py", 18, "MUT206", "peek", 1),
            blocker("app/reset.py", 2, "MUT205", "a", 1),
            blocker("app/reset.py", 6, "MUT205", "b", 1),
            blocker("app/reset.py", 10, "MUT205", "c", 1),
        ],
        "{report:#}"
    );
    assert_eq!(
        (
            &report["contract_blockers"]["count"],
            &report["contract_blockers"]["truncated"]
        ),
        (&json!(7), &json!(true))
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    let text = section(&out);
    assert!(
        text.contains("    trial: MUT201 0, MUT205 6 (sites below), so unresolved = \"ignore\"\n"),
        "{text}"
    );
    assert!(
        text.contains(
            "  Accesses heki cannot tie to a class, each keeping the blocks it reaches at \
             unresolved = \"ignore\":\n    app/admin.py:14  MUT205  refill: 1 candidate(s) in 1 \
             block(s)\n    app/admin.py:18  MUT206  peek: 1 candidate(s) in 1 block(s)\n"
        ) && text.contains(
            "    and 2 more site(s)\n    An annotation naming the object's class resolves such a \
             site: heki then judges the access by that class.\n"
        ),
        "{text}"
    );
    // Once each, not under every block it holds back.
    assert_eq!(text.matches("app/reset.py:2").count(), 1, "{text}");
    let all = recommend_json(&p, &["--ignore", "EFF201", "--all"]);
    assert_eq!(
        (
            all["contract_blockers"]["items"].as_array().unwrap().len(),
            &all["contract_blockers"]["truncated"]
        ),
        (7, &json!(false))
    );
}

/// The `scopes` of the boundary block that name `prefix` or the modules below it.
fn scopes_of(report: &Value, prefix: &str) -> Vec<String> {
    let block = candidate(report, "effect-boundaries", prefix);
    (block["entry"]["scopes"].as_array().unwrap().iter())
        .map(|v| v.as_str().unwrap().to_owned())
        .filter(|scope| {
            scope == prefix
                || scope.starts_with(&format!("{prefix}:"))
                || scope.starts_with(&format!("{prefix}."))
        })
        .collect()
}

#[test]
fn effect_boundaries_cover_modules_and_packages_reaching_no_blocking_call() {
    let p = layers("recommend_contract_boundaries");
    let report = recommend_json(&p, &[]);
    // Every boundary forbids the same effects: one block, high confidence even with unanalyzed
    // third-party calls (which are disclosed as caveats rather than blocking `ready`).
    assert_eq!(
        kept(&report),
        [(
            s("effect-boundaries"),
            strings(&["app.domain", "app.payments", "app.pricing", "lib"]),
            s("high"),
            Value::Null
        )],
        "{report:#}"
    );
    // A package is named by its own module and the modules below it, a namespace package too:
    // code its `__init__.py` gets later is inside the boundary. A module is named alone.
    let block = candidate(&report, "effect-boundaries", "lib");
    assert_eq!(
        block["entry"],
        json!({"name": "scopes without blocking calls",
               "scopes": ["app.domain.*", "app.payments", "app.pricing", "lib.*"],
               "forbid": ["blocking"], "message": common::RECOMMEND_BLOCKING_MESSAGE})
    );
    let declared = Project::new("recommend_contract_boundaries_declared");
    for file in ["lib/a.py", "lib/b.py"] {
        declared.write(file, &std::fs::read_to_string(p.dir.join(file)).unwrap());
    }
    declared
        .write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"lib\"\nscopes = {}\nforbid = [\"blocking\"]\n",
                json!(scopes_of(&report, "lib"))
            ),
        )
        .write(
            "lib/__init__.py",
            "import time\n\n\nasync def wait() -> None:\n    time.sleep(1)\n",
        );
    let (_, out, err) = declared.heki(&["check", "--output-format", "concise"]);
    assert!(out.contains("lib/__init__.py:5:5: EFF201"), "{out}{err}");
    // Called from other modules than the block's; a call of a library name without a catalog
    // entry: heki cannot see what it does.
    assert_eq!(
        block["evidence"]["audience"]["items"],
        json!(["app.http", "app.server", "tests.test_pricing"])
    );
    assert_eq!(
        block["evidence"]["unseen"]["items"],
        json!(["app.payments.charge", "app.payments.refund"])
    );
    assert_eq!(
        block["caveats"][0],
        json!("2 function(s) of the scopes reach code heki does not see")
    );
    let (_, out, _) = p.heki(&["recommend"]);
    assert!(
        section(&out).contains(
            "  effect-boundaries  app.domain, app.payments, app.pricing, ... (4 in all)  high\n    \
             12 function(s) in 6 module(s) reach no blocking call heki sees; called from 3 other \
             module(s); 2 reach code heki does not see (app.payments.charge, \
             app.payments.refund)\n    trial: EFF201 0\n"
        ),
        "{out}"
    );
    // The module reaching `requests.get`, and the tests, keep no boundary.
    assert!(
        targets(&report)
            .iter()
            .all(|target| target != "app.http" && !target.starts_with("tests")),
        "{report:#}"
    );
    assert!(report["rejected_contracts"].as_array().unwrap().is_empty());
}

#[test]
fn a_package_holding_a_test_module_names_its_other_modules_one_by_one() {
    let p = layers("recommend_contract_boundary_tests_inside");
    p.write(
        "app/domain/test_rules.py",
        "import time\n\nfrom app.domain.rules import check\n\n\ndef test_check() -> None:\n    \
         time.sleep(1)\n    assert check(1)\n",
    );
    let report = recommend_json(&p, &[]);
    // A wildcard would cover the test module, and its blocking call would reject the boundary.
    assert_eq!(
        scopes_of(&report, "app.domain"),
        ["app.domain", "app.domain.rules"]
    );
    let modules = &candidate(&report, "effect-boundaries", "app.domain")["evidence"]["modules"];
    assert!(
        modules["items"]
            .as_array()
            .unwrap()
            .contains(&json!("app.domain.rules"))
            && !modules["items"]
                .as_array()
                .unwrap()
                .contains(&json!("app.domain.test_rules")),
        "{modules:#}"
    );
    assert_eq!(scopes_of(&report, "lib"), ["lib.*"]);
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
}

/// A module whose body blocks as it is imported keeps its functions inside a wall against
/// blocking calls: the wall is the package, and its `exclude` leaves that body out.
#[test]
fn a_module_body_that_blocks_leaves_the_wall_by_its_functions() {
    let p = layers("recommend_contract_boundary_blocking_body");
    p.write(
        "lib/a.py",
        "import time\n\ntime.sleep(1)\n\n\ndef one() -> int:\n    return 1\n\n\n\
         def two() -> int:\n    return 2\n",
    );
    let report = recommend_json(&p, &[]);
    assert_eq!(
        candidate(&report, "effect-boundaries", "lib")["entry"]["scopes"],
        json!(["app.domain.*", "app.payments", "app.pricing",
               {"modules": ["lib.*"], "exclude": ["lib.a.<module>"]}])
    );
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
}

#[test]
fn only_a_test_file_is_test_code_not_a_module_defining_a_test_function() {
    let p = layers("recommend_contract_test_functions");
    // A Django-style `tests.py` (a test class's methods) in a package, and a `test_*` function
    // in a module that would qualify alone: the module is production code.
    p.write(
        "app/domain/tests.py",
        "from app.domain.rules import check\n\n\nclass RulesTests:\n    \
         def test_check(self) -> None:\n        assert check(1)\n",
    )
    .write(
        "lib/c.py",
        "from lib.a import one\n\n\ndef four() -> int:\n    return 4\n\n\n\
         def five() -> int:\n    return 5\n\n\ndef six() -> int:\n    return 6\n\n\n\
         def test_one() -> None:\n    assert one() == 1\n",
    );
    let report = recommend_json(&p, &[]);
    assert_eq!(
        scopes_of(&report, "app.domain"),
        ["app.domain", "app.domain.rules"]
    );
    assert_eq!(scopes_of(&report, "lib"), ["lib.*"]);
}

#[test]
fn a_module_a_pattern_cannot_name_gets_no_candidate() {
    let p = layers("recommend_contract_unnamed_modules");
    let functions = layers_module("route");
    // `[id]` is a character class to a glob, and `[1` does not parse as one. The only writer
    // of `Page.title` is in `notes[1`, which `allowed-writers` would have to name.
    let reader = |name: &str| {
        format!("from app.page import Page\n\n\ndef {name}(p: Page) -> str:\n    return p.title\n")
    };
    p.write("routes/[id].py", &functions)
        .write(
            "notes[1.py",
            &format!(
                "from app.page import Page\n\n\ndef rename(p: Page) -> None:\n    \
                 p.title = \"x\"\n\n\n{functions}"
            ),
        )
        .write(
            "app/page.py",
            "class Page:\n    def __init__(self) -> None:\n        self.title = \"\"\n",
        )
        .write("app/show.py", &reader("show"))
        .write("app/feed.py", &reader("feed"));
    let report = recommend_json(&p, &["--all"]);
    let targets = targets(&report);
    assert!(
        targets.contains(&s("lib"))
            && !targets
                .iter()
                .any(|t| t.contains('[') || t.contains("Page.title")),
        "{targets:?}"
    );
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
}

#[test]
fn a_file_heki_cannot_parse_makes_every_candidate_medium() {
    let p = owners("recommend_contract_unparsed");
    p.write("app/broken.py", "def broken(:\n");
    let (code, out, err) = p.heki(&["recommend", "--output-format", "json", "--ignore", "EFF201"]);
    assert_eq!(code, 0, "{err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    let kept = kept(&report);
    assert!(
        !kept.is_empty()
            && kept
                .iter()
                .all(|(_, _, confidence, unresolved)| confidence == "medium"
                    && unresolved == &json!("ignore")),
        "{report:#}"
    );
    assert!(
        (candidate(&report, "write-owners", "app.models.Order.items")["caveats"].as_array())
            .unwrap()
            .contains(&json!(
                "1 Python file(s) heki could not read or parse: their accesses are not seen"
            )),
        "{report:#}"
    );
    assert!(
        (report["config_toml"].as_str().unwrap()).contains(
            "\nunresolved = \"ignore\"  # heki may not see every read: 1 Python file(s) could \
             not be read or parsed\n"
        ),
        "{report:#}"
    );
}

#[test]
fn the_block_gives_the_reports_the_section_promised() {
    // `MUT106` reports a generator read twice: the block enables it.
    let reused = "def total_and_count(rows):\n    items = (r for r in rows)\n    total = sum(items)\n    \
                  count = len(list(items))\n    return total, count\n";
    for (file, existing) in [
        ("pyproject.toml", "[project]\nname = \"t\"\n"),
        ("heki.toml", "[lint]\nextend-select = [\"EFF105\"]\n"),
    ] {
        for (name, p) in [
            (
                "owners",
                owners(&format!("recommend_contract_trip_owners_{file}")),
            ),
            (
                "layers",
                layers(&format!("recommend_contract_trip_layers_{file}")),
            ),
        ] {
            p.write("app/reuse.py", reused);
            if file == "heki.toml" {
                std::fs::remove_file(p.dir.join("pyproject.toml")).unwrap();
            }
            p.write(file, existing);
            let every_rule = "ALL";
            let before = checked(&p, &["--select", every_rule, "--heuristic"]);
            let report = recommend_json(&p, &[]);
            assert!(
                !report["contracts"].as_array().unwrap().is_empty(),
                "{name}"
            );
            let block = report["config_toml"].as_str().unwrap();
            // The heki.toml form adds the rules to the array the file sets.
            let merged = if existing.contains("extend-select") {
                let line = block
                    .lines()
                    .find(|l| l.starts_with("extend-select"))
                    .unwrap();
                let rest: String = block
                    .split("\n\n")
                    .filter(|part| !part.starts_with("[lint]"))
                    .collect::<Vec<_>>()
                    .join("\n\n");
                applied(
                    &existing.replace("extend-select = [\"EFF105\"]", line),
                    &rest,
                )
            } else {
                applied(existing, block)
            };
            p.write(file, &merged);
            // No contract of the block reports.
            let after = checked(&p, &[]);
            let contract_rules = [
                "MUT201", "MUT203", "MUT204", "MUT205", "MUT206", "MUT207", "EFF201",
            ];
            assert!(
                after
                    .iter()
                    .all(|d| !contract_rules.contains(&d["rule_code"].as_str().unwrap())),
                "{name} {file}: {after:#?}\n{merged}"
            );
            // The rule the block enables reports what it promised.
            let promised = report["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["code"] == "MUT106")
                .unwrap();
            assert_eq!(promised["in_block"], json!(true), "{name} {file}");
            let mut106 = after.iter().filter(|d| d["rule_code"] == "MUT106").count();
            assert_eq!(json!(mut106), promised["reports"], "{name} {file}");
            // Every other report is unchanged.
            let others = |diags: &[Value]| -> Vec<Value> {
                diags
                    .iter()
                    .filter(|d| d["rule_code"] != "MUT106")
                    .cloned()
                    .collect()
            };
            let all_after = checked(&p, &["--select", every_rule, "--heuristic"]);
            assert_eq!(others(&all_after), others(&before), "{name} {file}");
        }
    }
}

#[test]
fn files_the_paths_leave_out_make_every_candidate_medium() {
    let p = layers("recommend_contract_left_out");
    let report = recommend_json(&p, &["app"]);
    let confidences: Vec<String> = kept(&report).into_iter().map(|c| c.2).collect();
    assert_eq!(confidences, ["medium"], "{report:#}");
    assert_eq!(
        candidate(&report, "effect-boundaries", "app.pricing")["caveats"],
        json!([
            "Python files below the project root were not analyzed: their accesses are not seen",
            "2 function(s) of the scopes reach code heki does not see",
            "accesses inside code heki cannot follow (unresolved calls, libraries without a \
             catalog) are not seen"
        ])
    );
    // An ownership candidate medium only because files were left out does not report the
    // accesses of unknown class either: there may be some in those files.
    let q = owners("recommend_contract_left_out_owners");
    q.write(
        "tests/test_store.py",
        "def test_store() -> None:\n    pass\n",
    );
    let report = recommend_json(&q, &["app", "--ignore", "EFF201"]);
    let kept = kept(&report);
    assert!(
        !kept.is_empty()
            && kept
                .iter()
                .all(|(_, _, confidence, unresolved)| confidence == "medium"
                    && unresolved == &json!("ignore")),
        "{report:#}"
    );
    let (_, out, _) = q.heki(&["recommend", "app", "--ignore", "EFF201"]);
    assert!(
        section(&out).contains(
            "  write-owners  app.models.Order.kind, app.models.Order.oid  medium\n    written \
             only while their objects are constructed; read in 2 other module(s)\n    trial: \
             MUT201 0, MUT205 0 (unresolved = \"ignore\", as for every medium candidate)\n"
        ),
        "{out}"
    );
    assert!(
        (report["config_toml"].as_str().unwrap()).contains(
            "\nunresolved = \"ignore\"  # heki may not see every write: Python files below the \
             project root were not analyzed\n"
        ),
        "{report:#}"
    );
}

#[test]
fn a_count_of_the_files_left_out_that_stops_early_makes_every_candidate_medium() {
    let p = layers("recommend_contract_count_stops");
    // Every Python file is analyzed, but the count stops in `data/` before it reaches them all.
    for i in 0..10_000 {
        p.write(&format!("data/f{i:05}.txt"), "");
    }
    let report = recommend_json(&p, &["app", "lib", "tests"]);
    assert_eq!(
        report["analyzed"]["left_out"],
        json!({"python_files": 0, "files": [], "truncated": true})
    );
    let confidences: Vec<String> = kept(&report).into_iter().map(|c| c.2).collect();
    assert!(
        !confidences.is_empty() && confidences.iter().all(|c| c == "medium"),
        "{report:#}"
    );
    assert!(
        (candidate(&report, "effect-boundaries", "app.pricing")["caveats"].as_array())
            .unwrap()
            .contains(&json!(
                "the count of the Python files below the project root stopped before the end: \
                 files it did not reach may be left out, and their accesses are not seen"
            )),
        "{report:#}"
    );
    assert!(
        report["notes"][0]
            .as_str()
            .unwrap()
            .starts_with("the count of the Python files below the project root stopped before"),
        "{report:#}"
    );
}

#[test]
fn what_the_configuration_declares_or_ignores_is_not_proposed() {
    let p = owners("recommend_contract_declared");
    p.write("app/pricing.py", &layers_module("pricing"));
    p.write("app/domain.py", &layers_module("domain"));
    p.write(
        "app/server.py",
        "from app.domain import domain_0\nfrom app.pricing import pricing_0\n\n\n\
         async def serve() -> int:\n    return domain_0() + pricing_0()\n",
    );
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n\
         [[tool.heki.write-owners]]\nname = \"Order.oid writers\"\ntargets = [\"Store.nothing\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"app.models.Order.oid writers\"\ntargets = [\"Store.none\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"items\"\ntargets = [\"Order.items\"]\nallowed-writers = [\"app.store.*\"]\n\n\
         [[tool.heki.write-owners]]\nname = \"kind\"\ntargets = [\"app.models.Order.kind\"]\n\n\
         [[tool.heki.read-owners]]\nname = \"cache\"\ntargets = [\"app.models.Order._cache\"]\nallowed-readers = [\"app.models\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"pricing\"\nscopes = [\"app.pricing\"]\nforbid = [\"blocking\"]\n\n\
         [[tool.heki.effect-boundaries]]\nname = \"domain sleeps\"\nscopes = [\"app.domain\"]\nforbid = [\"sleep\"]\n",
    );
    let report = recommend_json(&p, &["--all"]);
    let targets = targets(&report);
    // Declared: `Order.items` (a suffix target), `Order.kind`, `Order._cache`, and `app.pricing`
    // under a boundary forbidding every blocking effect. A boundary forbidding `sleep` only
    // leaves `app.domain` to propose.
    for target in [
        "app.models.Order.items",
        "app.models.Order.kind",
        "app.models.Order._cache",
        "app.pricing",
    ] {
        assert!(!targets.contains(&s(target)), "{target}: {targets:?}");
    }
    assert!(targets.contains(&s("app.domain")), "{targets:?}");
    // The names the configuration has for a block of one target: the full form, then a number.
    assert_eq!(
        candidate(&report, "write-owners", "app.models.Order.oid")["entry"]["name"],
        json!("app.models.Order.oid writers (2)")
    );
    // A kind whose rule the configuration ignores.
    let ignoring = recommend_json(&p, &["--ignore", "MUT203,EFF201", "--all"]);
    assert!(
        kept(&ignoring)
            .iter()
            .all(|(kind, _, _, _)| kind == "write-owners"),
        "{ignoring:#}"
    );
    // The `items` contract reports the write of `refill` on an object of unknown class
    // (`unresolved = "unique"`, its default), which fails `heki check` now.
    assert_eq!(
        ignoring["notes"],
        json!([
            "heki check fails on 1 report(s) shown now (exit code 1): a Ratchet baseline records \
             them, so that it fails only on new ones (`heki check --baseline heki-baseline.toml \
             --update-baseline`, then `baseline = \"heki-baseline.toml\"` in the configuration).",
            "the configuration ignores MUT203, so no read-owners contract is proposed",
            "the configuration ignores EFF201, so no effect-boundaries contract is proposed",
            common::recommend_candidates_note()
        ])
    );
}

/// A module of three functions that reach no blocking call.
fn layers_module(name: &str) -> String {
    (0..3)
        .map(|i| format!("def {name}_{i}() -> int:\n    return {i}\n\n\n"))
        .collect()
}

#[test]
fn a_selection_without_the_contract_rules_gets_them_from_the_block() {
    let p = owners("recommend_contract_selection");
    let report = recommend_json(&p, &["--select", "EFF101", "--ignore", "EFF201"]);
    assert_eq!(
        report["config"]["lint"],
        json!({"extend-select": ["MUT201", "MUT203", "MUT205", "MUT206"]})
    );
}

#[test]
fn a_rule_of_unresolved_accesses_the_configuration_ignores_stays_off() {
    let p = owners("recommend_contract_strict_ignored");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"EFF201\", \"MUT205\"]\n",
    );
    let report = recommend_json(&p, &[]);
    let unresolved = |kind: &str, target: &str| {
        let c = candidate(&report, kind, target);
        (c["confidence"].clone(), c["entry"]["unresolved"].clone())
    };
    // A high `write-owners` candidate sets `unresolved = "ignore"`; `read-owners` still reports.
    assert_eq!(
        unresolved("write-owners", "app.models.Order.kind"),
        (json!("high"), json!("ignore"))
    );
    assert_eq!(
        unresolved("read-owners", "app.models.Order._level"),
        (json!("high"), Value::Null)
    );
    let selected = &report["config"]["lint"]["extend-select"];
    assert!(
        !selected
            .as_array()
            .is_some_and(|rules| rules.contains(&json!("MUT205"))),
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend"]);
    assert!(
        section(&out).contains(
            "  write-owners  app.models.Order.kind, app.models.Order.oid  high\n    written only \
             while their objects are constructed; read in 2 other module(s)\n    trial: MUT201 0, \
             MUT205 0 (unresolved = \"ignore\": the configuration ignores MUT205)\n"
        ),
        "{out}"
    );
    assert!(
        (report["config_toml"].as_str().unwrap())
            .contains("\nunresolved = \"ignore\"  # the configuration ignores MUT205\n"),
        "{report:#}"
    );
}

/// A high ownership candidate takes `unresolved = "unique"`, the default, so its entry leaves the
/// key out, unless a defaults table of its kind in the configuration sets another value: then
/// the entry writes `"unique"` out, as the trial judged it. So it is with `fail`: an entry
/// writes `fail = true` only over a defaults table that sets `fail = false`, and fails the run.
#[test]
fn a_high_candidate_writes_the_default_unresolved_only_over_a_defaults_table() {
    let p = owners("recommend_contract_unique_defaults");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"EFF201\"]\n\n\
         [tool.heki.write-owners-defaults]\nunresolved = \"ignore\"\nfail = false\n",
    );
    let report = recommend_json(&p, &[]);
    let entry = |kind: &str, target: &str| candidate(&report, kind, target)["entry"].clone();
    let kind = entry("write-owners", "app.models.Order.kind");
    assert_eq!(
        (&kind["unresolved"], &kind["fail"]),
        (&json!("unique"), &json!(true)),
        "{report:#}"
    );
    let level = entry("read-owners", "app.models.Order._level");
    assert_eq!(
        (level.get("unresolved"), level.get("fail")),
        (None, None),
        "{report:#}"
    );
    let (_, out, _) = p.heki(&["recommend"]);
    assert!(
        out.contains("unresolved = \"unique\"\n  fail = true\n"),
        "{out}"
    );
}

#[test]
fn past_the_cap_candidates_are_not_tried() {
    let p = owners("recommend_contract_cap");
    // 31 contracts of the configuration leave one `write-owners` candidate to try.
    let declared: String = (0..31)
        .map(|i| {
            format!("[[tool.heki.write-owners]]\nname = \"c{i}\"\ntargets = [\"Store.n{i}\"]\n\n")
        })
        .collect();
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{declared}"),
    );
    let report = recommend_json(&p, &["--ignore", "EFF201,MUT203"]);
    assert_eq!(
        report["contracts_not_tried"],
        json!([{"kind": "write-owners", "tried": 1, "candidates": 7}])
    );
    // The first by rank, `Order.notes`, read in the most other modules, is tried and rejected.
    assert_eq!(kept(&report), []);
    assert_eq!(
        report["rejected_contracts"][0]["target"],
        json!("app.models.Order.notes")
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201,MUT203"]);
    assert!(
        section(&out).contains("\n  Not tried: 7 more write-owners candidate(s) past the first 1"),
        "{out}"
    );
    // Without a candidate to try, no trial runs.
    let none: String = (0..32)
        .map(|i| {
            format!("[[tool.heki.write-owners]]\nname = \"c{i}\"\ntargets = [\"Store.n{i}\"]\n\n")
        })
        .collect();
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{none}"),
    );
    let untried = recommend_json(&p, &["--ignore", "EFF201,MUT203"]);
    assert_eq!(untried["runs"], json!([{"label": "discovery"}]));
    assert_eq!(
        untried["contracts_not_tried"],
        json!([{"kind": "write-owners", "tried": 0, "candidates": 8}])
    );
}

#[test]
fn reports_an_inline_suppression_drops_are_counted_apart() {
    let p = owners("recommend_contract_suppressed");
    p.write(
        "app/admin.py",
        &ADMIN.replace(
            "    push(order.notes, \"x\")",
            "    push(order.notes, \"x\")  # heki: ignore[MUT201]",
        ),
    );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let notes = candidate(&report, "write-owners", "app.models.Order.notes");
    assert_eq!(
        (&notes["trial"]["reports"], &notes["trial"]["suppressed"]),
        (&json!({"MUT201": 0, "MUT205": 1}), &json!(1))
    );
    let (_, out, _) = p.heki(&["recommend", "--ignore", "EFF201"]);
    assert!(
        section(&out).contains(
            "    trial: MUT201 0, MUT205 1; 1 suppressed inline (sites below), so unresolved = \
             \"ignore\"\n"
        ),
        "{out}"
    );
    // Without the access of unknown class, the suppressed report alone keeps the block medium:
    // it may be a crossing of the contract, so the table is not ready to enable as it is.
    p.write(
        "app/admin.py",
        &ADMIN
            .replace(
                "    push(order.notes, \"x\")",
                "    push(order.notes, \"x\")  # heki: ignore[MUT201]",
            )
            .replace("def refill(o) -> None:\n    o.items = []\n", ""),
    );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    let notes = candidate(&report, "write-owners", "app.models.Order.notes");
    assert_eq!(
        (
            &notes["trial"]["reports"],
            &notes["trial"]["suppressed"],
            &notes["confidence"],
            &notes["entry"]["unresolved"],
            &notes["caveats"][0],
        ),
        (
            &json!({"MUT201": 0, "MUT205": 0}),
            &json!(1),
            &json!("medium"),
            &json!("ignore"),
            &json!(
                "1 report(s) of the trial are suppressed inline, and each may be a crossing of \
                 the contract"
            ),
        ),
        "{report:#}"
    );
    assert!(
        (report["config_toml"].as_str().unwrap()).contains(
            "\nunresolved = \"ignore\"  # heki may not see every write: 1 report(s) are \
             suppressed inline\n"
        ),
        "{report:#}"
    );
}

#[test]
fn a_scope_of_many_functions_lists_the_first_fifty() {
    let p = Project::new("recommend_contract_many_functions");
    // 55 functions reach a library name heki has no catalog entry for; the 5 it sees whole give
    // the wall its ground.
    let functions: String = (0..60)
        .map(|i| match i {
            0..55 => format!("def f{i:02}() -> None:\n    stripe.f{i:02}()\n\n\n"),
            _ => format!("def f{i:02}() -> None:\n    return None\n\n\n"),
        })
        .collect();
    p.write("wide.py", &format!("import stripe\n\n\n{functions}"))
        .write(
            "main.py",
            "import wide\n\n\nasync def main() -> None:\n    wide.f59()\n",
        );
    let report = recommend_json(&p, &[]);
    let evidence = &candidate(&report, "effect-boundaries", "wide")["evidence"];
    for (list, count) in [("functions", 60), ("unseen", 55)] {
        assert_eq!(
            (&evidence[list]["count"], &evidence[list]["truncated"]),
            (&json!(count), &json!(true))
        );
        assert_eq!(evidence[list]["items"].as_array().unwrap().len(), 50);
    }
    let (_, out, _) = p.heki(&["recommend"]);
    assert!(
        section(&out).contains(
            "    60 function(s) in 1 module(s) reach no blocking call heki sees; called from 1 other \
             module(s); 55 reach code heki does not see (wide.f00, wide.f01, wide.f02, ...)\n"
        ),
        "{out}"
    );
}

#[test]
fn a_block_setting_src_names_its_contracts_as_under_it() {
    // `import config.env` names `backend/config/env.py` once `backend` is a source root, which
    // renames the modules below it.
    let p = Project::new("recommend_contract_src");
    p.write(
        "backend/config/env.py",
        "import time\n\n\ndef load():\n    time.sleep(1)\n    return {}\n",
    )
    .write(
        "backend/main.py",
        "from config.env import load\nimport config.env\n\n\nasync def handler():\n    return \
         load()\n\n\nasync def other():\n    return config.env.load()\n",
    )
    .write(
        "backend/pricing.py",
        &format!(
            "{}async def serve() -> int:\n    return price_0()\n",
            layers_module("price")
        ),
    );
    let report = recommend_json(&p, &[]);
    assert_eq!(report["config"]["src"], json!(["backend"]));
    // The candidates come from a discovery run with the source root, named as under it, and the
    // trials and the verification run analyze the files with it.
    let expected = [(
        s("effect-boundaries"),
        strings(&["pricing"]),
        s("high"),
        Value::Null,
    )];
    assert_eq!(kept(&report), expected);
    assert_eq!(
        report["config"]["effect-boundaries"][0]["scopes"],
        json!(["pricing"])
    );
    assert_eq!(
        report["runs"],
        json!([{"label": "discovery"}, {"label": "source-roots"},
               {"label": "source-root-discovery"}, {"label": "contract-trial"},
               {"label": "verification"}])
    );
    // With `src` set, a run proposes the same.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki]\nsrc = [\"backend\"]\n",
    );
    assert_eq!(kept(&recommend_json(&p, &[])), expected);
}

#[test]
fn test_code_never_defines_an_owner() {
    let p = Project::new("recommend_contract_test_owner");
    let reader = |name: &str| {
        format!(
            "from app.job import Job\n\n\ndef {name}(job: Job) -> list[object]:\n    \
             return [job.state, job.log, job.done]\n"
        )
    };
    p.write("app/__init__.py", "")
        .write(
            "app/job.py",
            "class Job:\n    def __init__(self) -> None:\n        self.state = \"new\"\n        \
             self.log: list[str] = []\n        self.done = False\n\n\n\
             def note(job: Job, x: str) -> None:\n    job.log.append(x)\n\n\n\
             def close(job: Job) -> None:\n    job.done = True\n",
        )
        .write("app/show.py", &reader("show"))
        .write("app/feed.py", &reader("feed"))
        .write(
            "tests/test_job.py",
            "from app.job import Job\n\n\ndef finish(job: Job) -> None:\n    job.state = \
             \"done\"\n    job.log.append(\"x\")\n\n\ndef test_finish() -> None:\n    \
             finish(Job())\n",
        );
    let report = recommend_json(&p, &["--all"]);
    // `state` is written outside construction only by a test helper, `log` by the program and
    // by it: neither has an owner. `done` has one.
    let targets = targets(&report);
    assert!(
        targets.contains(&s("app.job.Job.done"))
            && !targets
                .iter()
                .any(|t| t.ends_with(".state") || t.ends_with(".log")),
        "{report:#}"
    );
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
}

/// A `Resolver` whose private `_register` writes `refs` through its own receiver, `Parser.reset`
/// clearing it, two modules reading it, and `caller` calling the method (in `app/plan.py`).
fn resolver(name: &str, caller: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/models.py",
            "class Resolver:\n    def __init__(self) -> None:\n        \
             self.refs: dict[str, str] = {}\n\n    \
             def _register(self, name: str) -> None:\n        self.refs[name] = name\n\n    \
             def register(self, name: str) -> None:\n        self._register(name)\n",
        )
        .write(
            "app/parser.py",
            "from app.models import Resolver\n\n\nclass Parser:\n    \
             def reset(self, resolver: Resolver) -> None:\n        resolver.refs.clear()\n",
        )
        .write(
            "app/plan.py",
            &format!(
                "from app.models import Resolver\n\n\ndef plan(resolver: Resolver) -> None:\n    \
                 {caller}\n"
            ),
        )
        .write(
            "app/views.py",
            "from app.models import Resolver\n\n\ndef show(resolver: Resolver) -> str:\n    \
             return str(resolver.refs)\n",
        )
        .write(
            "app/api.py",
            "from app.models import Resolver\n\n\ndef count(resolver: Resolver) -> int:\n    \
             return len(resolver.refs)\n",
        );
    p
}

#[test]
fn a_private_helpers_write_is_counted_where_its_callers_call_it() {
    // `plan` writes `refs` through `_register` on an object it is handed: the write is `plan`'s,
    // as `MUT201` judges it, so `refs` is written in two modules and has no owner.
    let p = resolver(
        "recommend_private_helper_writes",
        "resolver._register(\"x\")",
    );
    let report = recommend_json(&p, &[]);
    assert!(
        !targets(&report).contains(&s("app.models.Resolver.refs")),
        "{report:#}"
    );
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
    // Through the public `register`, which calls `_register` on its own receiver, the write is
    // the method's own: the table allows the parser and the methods' own receivers.
    p.write(
        "app/plan.py",
        "from app.models import Resolver\n\n\ndef plan(resolver: Resolver) -> None:\n    \
         resolver.register(\"x\")\n",
    );
    let report = recommend_json(&p, &[]);
    let refs = candidate(&report, "write-owners", "app.models.Resolver.refs");
    assert_eq!(
        (
            &refs["entry"]["allowed-writers"],
            &refs["entry"]["own-receiver"],
            &refs["trial"]["reports"],
            &refs["evidence"]["functions"]["items"],
        ),
        (
            &json!(["app.parser.Parser.*"]),
            &json!("allow"),
            &json!({"MUT201": 0, "MUT205": 0}),
            &json!(["app.models.Resolver.register", "app.parser.Parser.reset"]),
        ),
        "{report:#}"
    );
    // Without `register`, the parser calling `_register` on the resolver it is handed writes
    // from its own module: the writers are the parser's methods alone.
    p.write(
        "app/models.py",
        "class Resolver:\n    def __init__(self) -> None:\n        \
         self.refs: dict[str, str] = {}\n\n    \
         def _register(self, name: str) -> None:\n        self.refs[name] = name\n",
    )
    .write(
        "app/parser.py",
        "from app.models import Resolver\n\n\nclass Parser:\n    \
         def reset(self, resolver: Resolver) -> None:\n        resolver.refs.clear()\n\n    \
         def feed(self, resolver: Resolver) -> None:\n        resolver._register(\"y\")\n",
    )
    .write(
        "app/plan.py",
        "from app.models import Resolver\n\n\ndef plan(resolver: Resolver) -> int:\n    \
         return len(resolver.refs)\n",
    );
    let report = recommend_json(&p, &[]);
    let refs = candidate(&report, "write-owners", "app.models.Resolver.refs");
    assert_eq!(
        (
            &refs["entry"]["allowed-writers"],
            &refs["trial"]["reports"],
            &refs["evidence"]["functions"]["items"],
        ),
        (
            &json!(["app.parser.Parser.*"]),
            &json!({"MUT201": 0, "MUT205": 0}),
            &json!(["app.parser.Parser.feed", "app.parser.Parser.reset"]),
        ),
        "{report:#}"
    );
    // Every write passes through the private methods of `Resolver`, called in two modules:
    // `MUT201` allows a write when any function on its chain is an allowed writer, so the
    // table allows those methods, and the class pattern allows the same writes.
    p.write(
        "app/models.py",
        "class Resolver:\n    def __init__(self) -> None:\n        \
         self.refs: dict[str, str] = {}\n\n    \
         def _register(self, name: str) -> None:\n        self.refs[name] = name\n\n    \
         def _forget(self) -> None:\n        self.refs.clear()\n",
    )
    .write(
        "app/parser.py",
        "from app.models import Resolver\n\n\nclass Parser:\n    \
         def feed(self, resolver: Resolver) -> None:\n        resolver._register(\"y\")\n",
    )
    .write(
        "app/plan.py",
        "from app.models import Resolver\n\n\ndef plan(resolver: Resolver) -> None:\n    \
         resolver._forget()\n    resolver._register(\"x\")\n",
    );
    let report = recommend_json(&p, &[]);
    let refs = candidate(&report, "write-owners", "app.models.Resolver.refs");
    assert_eq!(
        (
            &refs["entry"]["allowed-writers"],
            &refs["trial"]["reports"],
            &refs["evidence"]["functions"]["items"],
            &refs["patterns"][0]["pattern"],
            &refs["patterns"][0]["kept"],
        ),
        (
            &json!(["app.models.Resolver.*"]),
            &json!({"MUT201": 0, "MUT205": 0}),
            &json!([
                "app.models.Resolver._forget",
                "app.models.Resolver._register"
            ]),
            &json!("app.models.Resolver.*"),
            &json!(true),
        ),
        "{report:#}"
    );
}

#[test]
fn a_subclass_writing_through_its_own_receiver_is_of_the_class_family() {
    let p = Project::new("recommend_contract_own_receiver");
    p.write("app/__init__.py", "")
        .write(
            "app/base.py",
            "class Base:\n    def __init__(self) -> None:\n        self.items: list[str] = []\n        \
             self.tags: list[str] = []\n        self.marks: list[str] = []\n        \
             self.name = \"\"\n        self._a = 1\n        self._b = 2\n        self._c = 3\n\n    \
             def add(self, x: str) -> None:\n        self.items.append(x)\n        \
             self.tags.append(x)\n\n    def a(self) -> int:\n        return self._a\n\n    \
             def b(self) -> int:\n        return self._b\n",
        )
        .write(
            "app/sub.py",
            "from app.base import Base\n\n\nclass Sub(Base):\n    def add_twice(self, x: str) -> \
             None:\n        self.items.append(x)\n        self.tags.append(x)\n        \
             self.marks.append(x)\n",
        )
        .write(
            "app/other.py",
            "from app.base import Base\n\n\nclass Other(Base):\n    def mark(self, x: str) -> \
             None:\n        self.marks.append(x)\n",
        )
        .write(
            "app/rename.py",
            "from app.base import Base\n\n\ndef rename(b: Base) -> None:\n    b.name = \"x\"\n",
        )
        .write(
            "app/show.py",
            "from app.base import Base\n\n\ndef show(b: Base) -> list[list[str]]:\n    \
             return [b.items, b.tags, b.marks]\n",
        )
        .write(
            "app/feed.py",
            "from app.sub import Sub\n\n\ndef feed(s: Sub) -> list[list[str]]:\n    \
             return [s.items, s.tags, s.marks]\n",
        );
    let report = recommend_json(&p, &[]);
    // The subclasses change their own lists through `self`, in modules of their own: the entries
    // allow that, and the subclasses' readers are the attributes' audience too.
    let items = candidate(&report, "write-owners", "app.base.Base.items");
    assert_eq!(
        (&items["entry"], &items["confidence"]),
        (
            &json!({"name": "attributes written by app.base.Base.* and through their own receiver",
                    "targets": ["app.base.Base.items", "app.base.Base.tags"],
                    "allowed-writers": ["app.base.Base.*"],
                    "message": "only the functions of `app.base.Base.*` and methods through \
                                their own receiver change these attributes after their object \
                                is constructed: change them there, or ask a maintainer to change \
                                this contract",
                    "own-receiver": "allow"}),
            &json!("high")
        )
    );
    assert_eq!(
        items["evidence"]["audience"]["items"],
        json!(["app.feed", "app.show"])
    );
    // `rename` writes another attribute of `Base`: no pattern is tried for the class.
    assert_eq!(items["patterns"], json!([]));
    // Only the subclasses' own methods change `marks`.
    assert_eq!(
        candidate(&report, "write-owners", "app.base.Base.marks")["entry"],
        json!({"name": "Base.marks writers", "targets": ["app.base.Base.marks"],
               "message": "only methods through their own receiver change these attributes \
                           after their object is constructed: change them there, or ask a \
                           maintainer to change this contract",
               "own-receiver": "allow"})
    );
    // Every private attribute of `Base` is read only by its methods: one pattern names them. It
    // also names those of the subclasses and those added later, which their own methods read
    // through `self`: the table allows that.
    let private = candidate(&report, "read-owners", "app.base.Base._a");
    assert_eq!(
        (
            &private["targets"],
            &private["entry"]["allowed-readers"],
            &private["entry"]["own-receiver"]
        ),
        (
            &json!(["app.base.Base._[!_]*"]),
            &json!(["app.base.Base.*"]),
            &json!("allow")
        )
    );
    let (_, out, _) = p.heki(&["recommend"]);
    let text = section(&out);
    for line in [
        "  write-owners  app.base.Base.items, app.base.Base.tags  high\n    written by 2 \
         function(s), outside app.base.Base only through their own receiver (app.base.Base.add, \
         app.sub.Sub.add_twice), changed in place; read in 2 other module(s)\n",
        "  write-owners  app.base.Base.marks  high\n    written by 2 function(s), only through \
         their own receiver (app.other.Other.mark, app.sub.Sub.add_twice), changed in place; \
         read in 2 other module(s)\n",
        "  read-owners  app.base.Base._[!_]*  high\n    read by 2 function(s), all in app.base \
         (Base.a, Base.b); their classes are used in 2 other module(s)\n",
        "    app.base.Base._[!_]* names every private attribute of the class and its subclasses, \
         also those added later, in place of app.base.Base._a, app.base.Base._b\n",
    ] {
        assert!(text.contains(line), "{line}\nin\n{text}");
    }
    // With the block, nothing is reported, also once `Sub` reads a private attribute of its own;
    // without `own-receiver`, the subclasses' writes and that read are.
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    );
    let reports = |p: &Project| -> Vec<(String, String)> {
        (checked(p, &[]).iter())
            .filter(|d| ["MUT201", "MUT203"].contains(&d["rule_code"].as_str().unwrap()))
            .map(|d| {
                (
                    d["rule_code"].as_str().unwrap().to_owned(),
                    d["path"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    assert_eq!(reports(&p), []);
    p.write(
        "app/sub.py",
        "from app.base import Base\n\n\nclass Sub(Base):\n    def __init__(self) -> None:\n        \
         super().__init__()\n        self._path = \"x\"\n\n    \
         def add_twice(self, x: str) -> None:\n        self.items.append(x)\n        \
         self.tags.append(x)\n        self.marks.append(x)\n\n    \
         def path(self) -> str:\n        return self._path\n",
    );
    assert_eq!(reports(&p), []);
    p.write(
        "pyproject.toml",
        &applied(
            "[project]\nname = \"t\"\n",
            &(block.lines())
                .filter(|line| !line.starts_with("own-receiver = "))
                .map(|line| format!("{line}\n"))
                .collect::<String>(),
        ),
    );
    let without = reports(&p);
    assert!(
        without.contains(&(s("MUT201"), s("app/sub.py")))
            && without.contains(&(s("MUT201"), s("app/other.py")))
            && without.contains(&(s("MUT203"), s("app/sub.py"))),
        "{without:?}"
    );
}

#[test]
fn a_table_whose_targets_a_class_pattern_of_another_names_is_left_out() {
    let p = Project::new("recommend_contract_covered");
    p.write("app/__init__.py", "")
        .write(
            "app/req.py",
            "class Request:\n    def __init__(self) -> None:\n        self._body = b\"\"\n        \
             self._form: dict[str, str] = {}\n\n    def body(self) -> bytes:\n        \
             return self._body\n\n    def form(self) -> dict[str, str]:\n        \
             return self._form\n",
        )
        .write(
            "app/sub.py",
            "from app.req import Request\n\n\nclass Sub(Request):\n    \
             def peek(self) -> bytes:\n        return self._body\n",
        )
        .write(
            "app/a.py",
            "from app.req import Request\n\n\ndef a() -> bytes:\n    return Request().body()\n",
        )
        .write(
            "app/b.py",
            "from app.req import Request\n\n\ndef b() -> dict[str, str]:\n    \
             return Request().form()\n",
        );
    let report = recommend_json(&p, &["--ignore", "EFF201"]);
    // `Sub` reads `_body` through its own receiver, and only `Request` reads `_form`: two
    // tables allowing the functions of `Request`, the first also the receiver. Its class
    // pattern names `_form` too, so the second table is left out.
    let tables: Vec<(&Value, &Value, &Value)> = (report["contracts"].as_array().unwrap().iter())
        .map(|c| {
            (
                &c["targets"],
                &c["entry"]["allowed-readers"],
                &c["entry"]["own-receiver"],
            )
        })
        .collect();
    assert_eq!(
        tables,
        [(
            &json!(["app.req.Request._[!_]*"]),
            &json!(["app.req.Request.*"]),
            &json!("allow")
        )],
        "{report:#}"
    );
}

#[test]
fn a_group_in_the_defaults_table_gives_the_candidate_trials_the_patterns_written_out() {
    let defaults =
        |writers: &str| format!("[write-owners-defaults]\nforbidden-writers = {writers}\n");
    let report = |name: &str, config: &str| {
        let p = owners(name);
        p.write("heki.toml", config);
        recommend_json(&p, &["--ignore", "EFF201", "--all"])
    };
    let none = report("recommend_defaults_none", "");
    let written_out = report(
        "recommend_defaults_written_out",
        &defaults("[\"app.util.push\", \"app.api\"]"),
    );
    let grouped = report(
        "recommend_defaults_group",
        &format!(
            "[groups]\nforbidden = [\"app.util.push\", \"app.api\"]\n\n{}",
            defaults("[\"@forbidden\"]")
        ),
    );
    assert_ne!(written_out["contracts"], none["contracts"]);
    assert_eq!(grouped["contracts"], written_out["contracts"]);
}

/// The takeaway of `heki recommend <args>` on the wall for a coding agent.
fn wall(p: &Project, args: &[&str]) -> String {
    let mut all = vec!["recommend"];
    all.extend_from_slice(args);
    let (_, out, _) = p.heki(&all);
    (out.lines())
        .find_map(|l| l.split_once(". Keep a rule the code follows today: "))
        .map(|(_, wall)| wall.to_owned())
        .unwrap_or_else(|| panic!("{out}"))
}

#[test]
fn the_wall_for_an_agent_is_the_high_block_with_the_most_modules_around_it() {
    let p = owners("recommend_contract_wall");
    // `Order` is used in more modules than any attribute of a write-owners block is read in.
    assert_eq!(
        wall(&p, &[]),
        "4 other module(s) use the class of app.models.Order._level, where an edit could read it. \
         The contract \"Order._level readers\" (high confidence, in the keys at the end) \
         makes heki check fail on such a read (Rules the code already follows)"
    );
    // Without read-owners candidates, the write-owners block with the most readers.
    assert_eq!(
        wall(&p, &["--ignore", "MUT203"]),
        "2 other module(s) read app.models.Order.kind and 1 more, where an edit could write them. \
         The contract \"attributes written only while constructed\" (high confidence, in the \
         keys at the end) makes heki check fail on such a write (Rules the code already \
         follows)"
    );
    let q = layers("recommend_contract_wall_boundary");
    assert_eq!(
        wall(&q, &[]),
        "12 function(s) of app.domain and 3 more reach no blocking call heki sees, called from 3 \
         other module(s). The contract \"scopes without blocking calls\" (high \
         confidence, in the keys at the end) makes heki check fail on an edit that makes one \
         reach a blocking call (Rules the code already follows)"
    );
}

/// The `effect-boundaries` blocks and the notes of `heki recommend` on `p`.
fn boundaries_and_notes(p: &Project) -> (Vec<Value>, Vec<String>) {
    let report = recommend_json(p, &[]);
    let blocks = (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == "effect-boundaries")
        .map(|c| c["targets"].clone())
        .collect();
    let notes = (report["notes"].as_array().unwrap().iter())
        .map(|n| n.as_str().unwrap().to_owned())
        .collect();
    (blocks, notes)
}

/// Three pure functions of a module, each calling `call`.
fn pure_module(call: &str) -> String {
    ["a", "b", "c"]
        .iter()
        .map(|f| format!("def {f}(x: int) -> int:\n    return {call}\n\n\n"))
        .collect()
}

#[test]
fn a_wall_against_blocking_calls_is_proposed_only_around_code_an_event_loop_runs() {
    const NOTE: &str = "module(s) reach no blocking call but no `async def` runs their code, so \
                        no effect-boundaries contract forbidding blocking calls is proposed for \
                        them";
    // A synchronous project: no wall, and the note says why.
    let sync = Project::new("recommend_boundary_sync");
    sync.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("calc.py", &pure_module("x + 1"))
        .write("report.py", &pure_module("x * 2"))
        .write("main.py", "import calc\nimport report\n\n\ndef main() -> int:\n    return calc.a(1) + report.a(2)\n");
    let (blocks, notes) = boundaries_and_notes(&sync);
    assert_eq!(blocks, Vec::<Value>::new());
    assert!(notes.contains(&format!("2 {NOTE}")), "{notes:#?}");
    let (_, text, _) = sync.heki(&["recommend"]);
    assert!(text.contains(&format!("2 {NOTE}")), "{text}");
    // An `async def` reaching `calc` through a helper of another module keeps its wall; `report`,
    // which no event loop runs, gets none. A function handed to a worker thread runs off the loop.
    let mixed = Project::new("recommend_boundary_async");
    mixed
        .write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("calc.py", &pure_module("x + 1"))
        .write("report.py", &pure_module("x * 2"))
        .write("helper.py", "import calc\n\n\ndef twice(x: int) -> int:\n    return calc.a(x) + calc.b(x)\n")
        .write(
            "server.py",
            "import asyncio\n\nimport helper\nimport report\n\n\n\
             async def handle(x: int) -> int:\n    return helper.twice(x) + await asyncio.to_thread(report.a, x)\n",
        );
    let (blocks, notes) = boundaries_and_notes(&mixed);
    assert_eq!(blocks, [json!(["calc"])]);
    assert!(notes.contains(&format!("1 {NOTE}")), "{notes:#?}");
}

/// A synchronous service: settings read from the environment, a command calling them, and a
/// core package whose functions read nothing, one of its module bodies checking the Python
/// version.
fn service(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/settings.py",
            "import os\n\n\ndef debug() -> bool:\n    return os.environ.get(\"DEBUG\") == \"1\"\n\n\n\
             def home() -> str | None:\n    return os.getenv(\"HOME\")\n",
        )
        .write("app/core/__init__.py", "")
        .write(
            "app/core/pricing.py",
            "def total(prices: list[int]) -> int:\n    return sum(prices)\n\n\n\
             def discount(total: int, rate: int) -> int:\n    return total - total * rate // 100\n\n\n\
             def tax(total: int) -> int:\n    return total // 10\n",
        )
        .write(
            "app/core/rules.py",
            "import sys\n\nLEGACY = sys.version_info < (3, 12)\n\n\n\
             def allowed(age: int) -> bool:\n    return age >= 18\n\n\n\
             def blocked(age: int) -> bool:\n    return not allowed(age)\n",
        )
        .write(
            "app/cli.py",
            "from app.core.pricing import total\nfrom app.settings import debug\n\n\n\
             def main(prices: list[int]) -> int:\n    if debug():\n        print(total(prices))\n    \
             return total(prices)\n",
        );
    p
}

const ENVIRONMENT_MESSAGE: &str = "no function here reads the environment it runs in: pass the \
                                   value in as an argument, or ask a maintainer to change this \
                                   contract";

#[test]
fn a_wall_against_environment_reads_surrounds_the_modules_reaching_none() {
    let p = service("recommend_boundary_environment");
    let report = recommend_json(&p, &[]);
    // `app.settings` reads the environment and `app.cli` reaches it through `debug`. The body of
    // `app.core.rules` checks the Python version: the wall is the package, with that body left
    // out by `exclude`, so its functions are inside, those added later too. No event loop runs
    // any of it, so no wall against blocking calls is proposed.
    assert_eq!(
        kept(&report),
        [(
            s("effect-boundaries"),
            strings(&["app.core"]),
            s("high"),
            Value::Null
        )],
        "{report:#}"
    );
    let block = candidate(&report, "effect-boundaries", "app.core");
    assert_eq!(
        block["entry"],
        json!({"name": "app.core without environment reads",
               "scopes": [{"modules": ["app.core.*"],
                           "exclude": ["app.core.rules.<module>"]}],
               "forbid": ["reads-environment"],
               "message": ENVIRONMENT_MESSAGE})
    );
    assert_eq!(block["evidence"]["audience"]["items"], json!(["app.cli"]));
    let notes: Vec<&str> = (report["notes"].as_array().unwrap().iter())
        .map(|n| n.as_str().unwrap())
        .collect();
    assert!(
        notes.contains(
            &"4 function(s) in 3 module(s) read the environment, so no effect-boundaries contract \
              forbidding reads-environment covers them: a wall over the whole package with a \
              baseline would hold them"
        ),
        "{notes:#?}"
    );
    let (_, out, _) = p.heki(&["recommend"]);
    assert!(
        section(&out).contains(
            "  effect-boundaries  app.core  high\n    5 function(s) in 3 module(s) reach no \
             environment read heki sees; called from 1 other module(s)\n    trial: EFF201 0\n"
        ),
        "{out}"
    );
    // With the block, a read of the environment added to the core is reported, with the message.
    let block_text = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block_text),
    );
    assert!(checked(&p, &[]).iter().all(|d| d["rule_code"] != "EFF201"));
    p.write(
        "app/core/pricing.py",
        "import os\n\n\ndef total(prices: list[int]) -> int:\n    \
         return sum(prices) * int(os.environ[\"RATE\"])\n",
    );
    let reported: Vec<Value> = (checked(&p, &[]).into_iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .collect();
    assert_eq!(reported.len(), 1, "{reported:#?}");
    let (_, full, _) = p.heki(&["check"]);
    assert!(full.contains(ENVIRONMENT_MESSAGE), "{full}");
    // A function added later to the module whose body is left out is inside the wall.
    p.write(
        "app/core/pricing.py",
        "def total(prices: list[int]) -> int:\n    return sum(prices)\n",
    )
    .write(
        "app/core/rules.py",
        "import os\nimport sys\n\nLEGACY = sys.version_info < (3, 12)\n\n\n\
         def allowed(age: int) -> bool:\n    return age >= 18\n\n\n\
         def strict() -> bool:\n    return os.getenv(\"STRICT\") == \"1\"\n",
    );
    let reported: Vec<(String, u64)> = (checked(&p, &[]).into_iter())
        .filter(|d| d["rule_code"] == "EFF201")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
            )
        })
        .collect();
    assert_eq!(reported, [(s("app/core/rules.py"), 12)]);
}

#[test]
fn a_module_a_boundary_keeps_from_the_environment_gets_no_other_one() {
    let p = service("recommend_boundary_environment_declared");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"rules\"\n\
         scopes = [\"app.core.rules\"]\nforbid = [\"reads-environment\"]\n",
    );
    // The package is no longer one scope: its other module keeps a wall of its own.
    let report = recommend_json(&p, &[]);
    assert_eq!(
        kept(&report),
        [(
            s("effect-boundaries"),
            strings(&["app.core.pricing"]),
            s("high"),
            Value::Null
        )],
        "{report:#}"
    );
    assert_eq!(
        candidate(&report, "effect-boundaries", "app.core.pricing")["entry"]["scopes"],
        json!(["app.core.pricing"])
    );
    // A boundary whose scopes also take the functions passed to a call, against blocking calls
    // or the environment, leaves the same candidates: a `passed-to` table draws no wall around
    // the module of the function it names.
    for forbid in [
        "\"reads-environment\"",
        "\"blocking\", \"reads-environment\"",
    ] {
        p.write(
            "pyproject.toml",
            &format!(
                "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"rules\"\n\
                 scopes = [\"app.core.rules\", {{ passed-to = \"app.core.pricing.total\", parameter = \"prices\" }}]\n\
                 forbid = [{forbid}]\n"
            ),
        );
        let report = recommend_json(&p, &[]);
        assert_eq!(
            candidate(&report, "effect-boundaries", "app.core.pricing")["entry"]["scopes"],
            json!(["app.core.pricing"]),
            "{forbid}"
        );
    }
    // A body the wall holds that calls a library heki has no catalog entry for is disclosed in
    // `evidence.unseen` and caveats without downgrading high confidence.
    let pricing = std::fs::read_to_string(p.dir.join("app/core/pricing.py")).unwrap();
    p.write(
        "app/core/pricing.py",
        &format!("import somelib\n\nTABLE = somelib.build_table()\n\n\n{pricing}"),
    );
    let report = recommend_json(&p, &[]);
    let block = candidate(&report, "effect-boundaries", "app.core.pricing");
    assert_eq!(block["entry"]["scopes"], json!(["app.core.pricing"]));
    assert_eq!(block["confidence"], "high");
    assert_eq!(block["ready"], json!(true));
    assert_eq!(
        block["evidence"]["unseen"]["items"],
        json!(["app.core.pricing.<module>"])
    );
}

#[test]
fn candidates_with_the_same_allowances_are_one_table_whatever_their_confidence() {
    let p = Project::new("recommend_same_allowances");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write(
            "shop/models.py",
            "class Cart:\n    def __init__(self) -> None:\n        self.count = 0\n\n\n\
             class Order:\n    def __init__(self) -> None:\n        self.total = 0\n\n\n\
             class Stock:\n    def __init__(self) -> None:\n        self.level = 0\n\n\n\
             class Ledger:\n    def __init__(self) -> None:\n        self.balance = 0\n\n\n\
             def bump_cart(c: Cart) -> None:\n    c.count += 1\n\n\n\
             def bump_order(o: Order) -> None:\n    o.total += 1\n\n\n\
             def bump_stock(s: Stock) -> None:\n    s.level += 1\n",
        )
        .write(
            "shop/admin.py",
            "from shop.models import Ledger\n\n\ndef settle(l: Ledger) -> None:\n    l.balance += 1\n",
        )
        .write(
            "shop/views.py",
            "from shop.models import Cart, Ledger, Order, Stock\n\n\n\
             def show(c: Cart, o: Order, s: Stock, l: Ledger) -> int:\n    \
             return c.count + o.total + s.level + l.balance\n",
        )
        .write(
            "shop/api.py",
            "from shop.models import Cart, Ledger, Order, Stock\n\n\n\
             def get(c: Cart, o: Order, s: Stock, l: Ledger) -> int:\n    \
             return c.count + o.total + s.level + l.balance\n",
        )
        // An access on an object of unknown class makes the `Stock.level` candidate medium.
        .write("shop/poke.py", "def poke(thing) -> None:\n    thing.level = 5\n");
    let report = recommend_json(&p, &[]);
    let writes: Vec<(Value, Value, Value)> = (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == "write-owners")
        .map(|c| {
            (
                c["targets"].clone(),
                c["entry"]["unresolved"].clone(),
                c["confidence"].clone(),
            )
        })
        .collect();
    // The three entries allowing `shop.models` are one table, which reports accesses on objects
    // of unknown class only when every candidate would. `Ledger`, written from another module,
    // keeps its own. Each class's pattern names its attributes.
    assert_eq!(
        writes,
        [
            (
                json!([
                    "shop.models.Cart.*",
                    "shop.models.Order.*",
                    "shop.models.Stock.*"
                ]),
                json!("ignore"),
                json!("medium")
            ),
            (json!(["shop.models.Ledger.*"]), Value::Null, json!("high")),
        ],
        "{report:#}"
    );
}

/// A ledger and an index each changed by methods that only functions of their module call, a
/// log changed by a method another module calls, and a visitor method only `getattr` runs.
const LEDGER: &str = r#"class Ledger:
    def __init__(self) -> None:
        self.entries: list[str] = []
        self.total = 0

    def record(self, entry: str) -> None:
        self.entries.append(entry)
        self._recount()

    def _recount(self) -> None:
        self.total = len(self.entries)

    def size(self) -> int:
        return len(self.entries)


class Index:
    def __init__(self) -> None:
        self.keys: list[str] = []

    def put(self, key: str) -> None:
        self.keys.append(key)


class Log:
    def __init__(self) -> None:
        self.lines: list[str] = []

    def write(self, line: str) -> None:
        self.lines.append(line)


class Visitor:
    def __init__(self) -> None:
        self.seen: list[str] = []

    def visit_name(self, name: str) -> None:
        self.seen.append(name)

    def visit(self, kind: str, value: str) -> None:
        getattr(self, "visit_" + kind)(value)


def post(ledger: Ledger, index: Index, entry: str) -> None:
    ledger.record(entry)
    index.put(entry)
"#;

const LEDGER_VIEWS: &str = r#"from app.ledger import Index, Ledger, Log, Visitor


def show(ledger: Ledger, index: Index, log: Log, visitor: Visitor) -> str:
    log.write("shown")
    return f"{ledger.entries} {ledger.total} {ledger.size()} {index.keys} {log.lines} {visitor.seen}"
"#;

fn ledger(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/ledger.py", LEDGER)
        .write("app/views.py", LEDGER_VIEWS)
        .write(
            "app/tally.py",
            "class Tally:\n    def __init__(self) -> None:\n        self.n = 0\n\n    \
             def bump(self) -> None:\n        self.n += 1\n\n\n\
             def count(xs: list[int]) -> int:\n    t = Tally()\n    for _ in xs:\n        \
             t.bump()\n    return t.n\n",
        );
    p
}

/// The `call-owners` blocks of a report.
fn call_blocks(report: &Value) -> Vec<&Value> {
    (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == "call-owners")
        .collect()
}

/// Two methods of a subclass in another module call `Ledger.record` through their own receiver:
/// the table allows them with `own-receiver = "allow"` and names them in a comment.
#[test]
fn a_call_owners_table_names_the_methods_calling_through_their_own_receiver() {
    let p = ledger("recommend_call_owners_own_receiver");
    p.write(
        "app/special.py",
        "from app.ledger import Ledger\n\n\nclass Special(Ledger):\n    \
         def again(self) -> None:\n        self.record(\"again\")\n\n    \
         def twice(self) -> None:\n        self.record(\"one\")\n        self.record(\"two\")\n",
    );
    let report = recommend_json(&p, &[]);
    let block = report["config_toml"].as_str().unwrap();
    assert!(
        block.contains(
            "\nown-receiver = \"allow\"  # app.special.Special.again and 1 more call them \
             through self\n"
        ),
        "{block}"
    );
}

#[test]
fn call_owners_candidates_are_the_methods_changing_their_object_their_module_calls() {
    let p = ledger("recommend_call_owners");
    let report = recommend_json(&p, &[]);
    // `Ledger.record` and `Index.put` are called by `post`, `Ledger._recount` by `record`: one
    // block allowing the functions of the module. `Log.write` is called in another module,
    // nothing heki resolves calls `Visitor.visit_name`, and no other module uses `Tally`.
    let blocks = call_blocks(&report);
    assert_eq!(blocks.len(), 1, "{report:#}");
    let message = "only the functions of `app.ledger` call these methods, which change their \
                   object: call them from there, or ask a maintainer to change this contract";
    assert_eq!(
        (
            &blocks[0]["targets"],
            &blocks[0]["candidates"],
            &blocks[0]["entry"],
            &blocks[0]["confidence"],
            &blocks[0]["trial"]["reports"],
        ),
        (
            &json!([
                "app.ledger.Index.put",
                "app.ledger.Ledger._recount",
                "app.ledger.Ledger.record"
            ]),
            &json!(3),
            &json!({"name": "methods called by app.ledger",
                    "targets": ["app.ledger.Index.put", "app.ledger.Ledger._recount",
                                "app.ledger.Ledger.record"],
                    "allowed-callers": ["app.ledger"], "message": message}),
            &json!("high"),
            &json!({"MUT204": 0, "MUT207": 0}),
        ),
        "{report:#}"
    );
    assert_eq!(
        (
            &blocks[0]["evidence"]["functions"]["items"],
            &blocks[0]["evidence"]["audience"]["items"]
        ),
        (
            &json!(["app.ledger.Ledger.record", "app.ledger.post"]),
            &json!(["app.views"])
        )
    );
    let (_, out, _) = p.heki(&["recommend"]);
    let section = section(&out);
    for line in [
        "  call-owners  app.ledger.Index.put, app.ledger.Ledger._recount, app.ledger.Ledger.record  \
         high\n",
        "    called by 2 function(s), all in app.ledger (Ledger.record, post); their classes are \
         used in 1 other module(s)\n",
        "    trial: MUT204 0, MUT207 0 (unresolved = \"unique\")\n",
    ] {
        assert!(section.contains(line), "{line}{section}");
    }
    // With the block applied, a call from another module fails the run with the message.
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    )
    .write(
        "app/api.py",
        "from app.ledger import Ledger\n\n\ndef undo(ledger: Ledger) -> None:\n    \
         ledger.record(\"undo\")\n",
    );
    let (code, out, _) = p.heki(&["check", "--output-format", "json"]);
    let reports: Vec<Value> = serde_json::from_str(&out).unwrap();
    let calls: Vec<(&Value, &Value, &Value)> = (reports.iter())
        .filter(|d| d["rule_code"] == "MUT204")
        .map(|d| (&d["path"], &d["severity"], &d["help"]))
        .collect();
    assert_eq!(code, 1, "{out}");
    assert_eq!(calls.len(), 1, "{out}");
    assert_eq!(
        (calls[0].0, calls[0].1),
        (&json!("app/api.py"), &json!("error"))
    );
    assert!(calls[0].2.as_str().unwrap().starts_with(message), "{out}");
}

#[test]
fn a_shared_name_keeps_a_table_medium_when_it_or_a_method_beside_it_is_public() {
    let blocks = |extra: &str| -> Value {
        let p = ledger("recommend_call_owners_shared");
        p.write("app/cache.py", extra);
        let report = recommend_json(&p, &[]);
        let blocks = call_blocks(&report);
        assert_eq!(blocks.len(), 1, "{report:#}");
        let block = blocks[0];
        json!([
            block["confidence"],
            block["ready"],
            block["entry"]["unresolved"],
            block["shared_names"],
            block["caveats"][0]
        ])
    };
    // Another class has the private `_recount`, beside the public `record` and `put`: a public
    // method is often one other code is meant to call, so the table wants a review. It still
    // reports the calls of `_recount` where a caller passes a `Ledger`.
    assert_eq!(
        blocks("class Cache:\n    def _recount(self) -> None:\n        pass\n"),
        json!([
            "medium",
            false,
            null,
            ["_recount"],
            "other classes of the project have _recount too, and the table names public methods \
             (put, record): such a method is often one other code is meant to call, so the table \
             wants a review"
        ])
    );
    // Another class has the public `put`: a name of a protocol or of an API other code uses.
    assert_eq!(
        blocks("class Cache:\n    def put(self, key: str) -> None:\n        pass\n"),
        json!([
            "medium",
            false,
            null,
            ["put"],
            "put is public, and other classes of the project have it too: such a name is often \
             one of a protocol or of an API other code uses, so the table wants a review"
        ])
    );
    assert_eq!(
        blocks(
            "class Cache:\n    def put(self, key: str) -> None:\n        pass\n\n    \
             def record(self, key: str) -> None:\n        pass\n"
        ),
        json!([
            "medium",
            false,
            null,
            ["put", "record"],
            "put, record are public, and other classes of the project have them too: such a name \
             is often one of a protocol or of an API other code uses, so the table wants a review"
        ])
    );
}

#[test]
fn a_subclass_calling_through_its_own_receiver_allows_the_receiver() {
    let p = Project::new("recommend_call_owners_receiver");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write(
            "app/base.py",
            "class Base:\n    def __init__(self) -> None:\n        self.marks: list[str] = []\n\n    \
             def mark(self, m: str) -> None:\n        self.marks.append(m)\n\n    \
             def run(self) -> None:\n        self.mark(\"run\")\n",
        )
        .write(
            "app/sub.py",
            "from app.base import Base\n\n\nclass Sub(Base):\n    def go(self) -> None:\n        \
             self.mark(\"go\")\n",
        )
        .write(
            "app/views.py",
            "from app.base import Base\n\n\ndef marks(b: Base) -> list[str]:\n    return b.marks\n",
        );
    let report = recommend_json(&p, &[]);
    let blocks = call_blocks(&report);
    assert_eq!(blocks.len(), 1, "{report:#}");
    assert_eq!(
        (&blocks[0]["entry"], &blocks[0]["confidence"]),
        (
            &json!({"name": "Base.mark callers", "targets": ["app.base.Base.mark"],
                    "allowed-callers": ["app.base.Base.*"],
                    "message": "only the functions of `app.base.Base.*` and methods through \
                                their own receiver call these methods, which change their \
                                object: call them from there, or ask a maintainer to change \
                                this contract",
                    "own-receiver": "allow"}),
            &json!("high")
        ),
        "{report:#}"
    );
    // A call on an object of unknown class may be a call of the method: the candidate is
    // medium, and the entry ignores such calls.
    p.write("app/misc.py", "def poke(x) -> None:\n    x.mark(\"?\")\n");
    let report = recommend_json(&p, &[]);
    let blocks = call_blocks(&report);
    assert_eq!(
        (
            &blocks[0]["confidence"],
            &blocks[0]["entry"]["unresolved"],
            &blocks[0]["trial"]["reports"],
        ),
        (
            &json!("medium"),
            &json!("ignore"),
            &json!({"MUT204": 0, "MUT207": 1})
        ),
        "{report:#}"
    );
    // A private helper's call through its own receiver is judged where the helper is called:
    // here on another object, from a module that is not the class's. No candidate, and so no
    // rejected one either.
    p.write(
        "app/sub.py",
        "from app.base import Base\n\n\nclass Sub(Base):\n    def go(self) -> None:\n        \
         self.mark(\"go\")\n\n    def _redo(self) -> None:\n        self.mark(\"redo\")\n",
    )
    .write(
        "app/jobs.py",
        "from app.sub import Sub\n\n\ndef redo(s: Sub) -> None:\n    s._redo()\n",
    );
    let report = recommend_json(&p, &[]);
    assert!(call_blocks(&report).is_empty(), "{report:#}");
    assert_eq!(report["rejected_contracts"], json!([]), "{report:#}");
}

#[test]
fn a_method_a_call_owners_target_names_is_not_proposed() {
    let p = ledger("recommend_call_owners_declared");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.call-owners]]\nname = \"records\"\n\
         targets = [\"app.ledger.Ledger.record\"]\nallowed-callers = [\"app.ledger\"]\n",
    );
    let report = recommend_json(&p, &[]);
    let mut proposed: Vec<&Value> = (call_blocks(&report).into_iter())
        .flat_map(|b| b["targets"].as_array().unwrap())
        .collect();
    proposed.sort_by_key(|t| t.as_str());
    assert_eq!(
        proposed,
        [
            &json!("app.ledger.Index.put"),
            &json!("app.ledger.Ledger._recount")
        ],
        "{report:#}"
    );
    // A configuration ignoring `MUT204` gets no `call-owners` candidate.
    p.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"MUT204\"]\n",
    );
    let report = recommend_json(&p, &[]);
    assert!(call_blocks(&report).is_empty(), "{report:#}");
}

fn contracts_of<'a>(report: &'a Value, kind: &str) -> Vec<&'a Value> {
    (report["contracts"].as_array().unwrap().iter())
        .filter(|c| c["kind"] == kind)
        .collect()
}

#[test]
fn a_scope_whose_package_imports_the_submodule_ambiguously_is_left_out() {
    let p = Project::new("recommend_ambiguous_submodule_scope");
    p.write(
        "grpcio_tests/setup.py",
        "import os\nsys.path.insert(0, os.path.abspath(\".\"))\nimport python_version\n\
         INSTALL_REQUIRES = ()\nCOMMAND_CLASS = {}\n",
    )
    .write("grpcio_tests/python_version.py", "")
    .write("grpcio_testing/python_version.py", "")
    .write(
        "grpcio_testing/grpc_testing/_server/__init__.py",
        "from grpc_testing._server import _server\n\n\n\
         def server_from_dictionary(descriptors_to_servicers, time):\n    \
         return _server.server_from_descriptor_to_servicers()\n",
    )
    .write(
        "grpcio_testing/grpc_testing/_server/_server.py",
        "def _unary_unary_service(request):\n    \
         def service(implementation, rpc, servicer_context):\n        \
         _service.unary_unary(implementation, rpc, request, servicer_context)\n        \
         self._invoke()\n\n    \
         def invoke_unary_stream():\n        self._invoke()\n\n\n\
         def _deadline_and_handler(requests_closed, time, timeout):\n    \
         return None, _handler.handler_without_deadline(requests_closed)\n",
    );
    let report = recommend_json(&p, &[]);
    assert!(
        contracts_of(&report, "effect-boundaries").is_empty(),
        "{report:#}"
    );
    // Removing the colliding module lets recommend infer `grpcio_testing` as a source root, where
    // the import resolves to the submodule itself and the scope is unambiguous.
    std::fs::remove_file(p.dir.join("grpcio_tests/python_version.py")).unwrap();
    let report = recommend_json(&p, &[]);
    let blocks = contracts_of(&report, "effect-boundaries");
    assert_eq!(blocks.len(), 1, "{report:#}");
    assert_eq!(blocks[0]["entry"]["scopes"], json!(["grpc_testing.*"]));
}

#[test]
fn a_scope_made_ambiguous_by_a_star_import_is_left_out_and_other_output_stays() {
    let p = Project::new("recommend_ambiguous_star_import_scope");
    p.write(
        "pkg/__init__.py",
        "from . import util as util\nfrom .helpers import *\n",
    )
    .write(
        "pkg/util.py",
        "def add(a, b):\n    return a + b\n\n\n\
         def mul(a, b):\n    return a * b\n\n\n\
         def neg(a):\n    return -a\n",
    )
    .write(
        "pkg/safe.py",
        "def inc(a):\n    return a + 1\n\n\n\
         def dec(a):\n    return a - 1\n\n\n\
         def sq(a):\n    return a * a\n",
    )
    .write("pkg/helpers.py", "def double(x):\n    return 2 * x\n");
    for name in ["a", "b", "c"] {
        p.write(
            &format!("pkg/{name}.py"),
            "import time\nfrom . import safe, util\n\n\n\
             async def f():\n    time.sleep(1)\n    \
             return util.add(1, 2) + util.mul(2, 3) + util.neg(1) + \
             safe.inc(1) + safe.dec(1) + safe.sq(2)\n",
        );
    }
    let report = recommend_json(&p, &[]);
    assert_eq!(report["reports_now"]["exact"], json!(3), "{report:#}");
    let scopes: Vec<&Value> = (contracts_of(&report, "effect-boundaries").into_iter())
        .flat_map(|b| b["entry"]["scopes"].as_array().unwrap())
        .collect();
    assert_eq!(scopes, vec![&json!("pkg.safe")], "{report:#}");
}

#[test]
fn a_package_class_shadowing_a_submodule_omits_ambiguous_candidates() {
    let p = Project::new("recommend_ambiguous_class_shadow");
    p.write("pkg/__init__.py", "class util:\n    pass\n")
        .write(
            "pkg/util.py",
            "import os\n\nFLAG = os.environ.get(\"FLAG\")\n\n\n\
             class Store:\n    def __init__(self):\n        self.items = []\n        self._n = 0\n\n    \
             def bump(self):\n        self._n += 1\n\n\n\
             def add(store: Store, x):\n    store.items.append(x)\n\n\n\
             def peek(store: Store):\n    return store._n\n\n\n\
             def touch(store: Store):\n    store.bump()\n",
        )
        .write(
            "pkg/reader.py",
            "import os\nfrom pkg.util import Store\n\n\n\
             def show(s: Store):\n    return os.environ.get(\"X\"), s.items\n",
        )
        .write(
            "pkg/other.py",
            "from pkg.util import Store\n\n\n\
             def show(s: Store):\n    return s.items\n",
        );
    let report = recommend_json(&p, &[]);
    assert!(
        contracts_of(&report, "effect-boundaries").is_empty(),
        "{report:#}"
    );
    assert!(
        contracts_of(&report, "write-owners").is_empty(),
        "{report:#}"
    );
    assert!(
        contracts_of(&report, "read-owners").is_empty(),
        "{report:#}"
    );
    assert!(
        contracts_of(&report, "call-owners").is_empty(),
        "{report:#}"
    );
}

#[test]
fn a_candidate_inheriting_an_ambiguous_default_is_left_out() {
    let p = Project::new("recommend_ambiguous_default");
    p.write(
        "heki.toml",
        "[effect-boundaries-defaults]\nexclude = [\"pkg.util\"]\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/util.py", "def helper():\n    return 1\n")
    .write(
        "pkg/pure.py",
        "async def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n",
    )
    .write(
        "pkg/caller.py",
        "import time\n\n\nasync def run():\n    time.sleep(1)\n",
    );
    let report = recommend_json(&p, &[]);
    assert_eq!(
        contracts_of(&report, "effect-boundaries").len(),
        1,
        "{report:#}"
    );
    p.write("pkg/__init__.py", "util = None\n");
    let report = recommend_json(&p, &[]);
    assert!(
        contracts_of(&report, "effect-boundaries").is_empty(),
        "{report:#}"
    );
    // An ambiguous default `scopes` is always overridden by generated boundaries.
    p.write(
        "heki.toml",
        "[effect-boundaries-defaults]\nscopes = [\"pkg.util\"]\n",
    );
    let report = recommend_json(&p, &[]);
    let boundaries = contracts_of(&report, "effect-boundaries");
    assert_eq!(boundaries.len(), 1, "{report:#}");
    assert_eq!(boundaries[0]["entry"]["scopes"], json!(["pkg.pure"]));
    // An ambiguous default `allowed-writers` drops only a candidate that leaves it empty.
    p.write(
        "heki.toml",
        "[write-owners-defaults]\nallowed-writers = [\"pkg.util\"]\n",
    )
    .write(
        "pkg/models.py",
        "class Box:\n    def __init__(self):\n        self.fixed = 1\n        self.items = []\n\n\n\
         def push(b: Box, x):\n    b.items.append(x)\n",
    )
    .write(
        "pkg/r1.py",
        "from pkg.models import Box\n\n\ndef read(b: Box):\n    return b.fixed, b.items\n",
    )
    .write(
        "pkg/r2.py",
        "from pkg.models import Box\n\n\ndef read(b: Box):\n    return b.fixed, b.items\n",
    );
    let report = recommend_json(&p, &[]);
    let writes = contracts_of(&report, "write-owners");
    assert_eq!(writes.len(), 1, "{report:#}");
    assert_eq!(writes[0]["candidates"], json!(1), "{report:#}");
    assert_eq!(
        writes[0]["entry"]["allowed-writers"],
        json!(["pkg.models"]),
        "{report:#}"
    );
}

#[test]
fn a_setattr_subscript_target_with_an_ambiguous_prefix_is_left_out() {
    let p = Project::new("recommend_ambiguous_setattr_subscript");
    p.write(
        "pkg/__init__.py",
        "class C:\n    def fill(self):\n        setattr(self, \"data.x['key']\", 10)\n",
    )
    .write("pkg/C/data/__init__.py", "")
    .write("pkg/C/data/x.py", "")
    .write(
        "pkg/a.py",
        "from pkg import C\n\n\ndef read_a(c: C):\n    return getattr(c, \"data.x['key']\")\n",
    )
    .write(
        "pkg/b.py",
        "from pkg import C\n\n\ndef read_b(c: C):\n    return getattr(c, \"data.x['key']\")\n",
    );
    let report = recommend_json(&p, &[]);
    assert_eq!(contracts_of(&report, "write-owners").len(), 1, "{report:#}");
    p.write("pkg/C/data/__init__.py", "x = None\n");
    let report = recommend_json(&p, &[]);
    assert!(
        contracts_of(&report, "write-owners").is_empty(),
        "{report:#}"
    );
}

/// `existing` with `block` added as a user would: the block's tables after the file's own.
fn applied(existing: &str, block: &str) -> String {
    format!("{existing}\n{block}")
}

#[test]
fn concentrated_effect_boundaries_propose_clean_and_outlier_walls() {
    let p = Project::new("recommend_concentrated_effect_walls");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/db/__init__.py", "")
        .write(
            "app/db/repo.py",
            (0..10).fold(
                String::from("import sqlite3\n\n\n"),
                |mut s, i| {
                    s.push_str(&format!(
                        "def q{i}(c: sqlite3.Connection) -> None:\n    c.execute(\"SELECT {i}\")\n\n\n"
                    ));
                    s
                },
            )
            .as_str(),
        )
        .write("app/net/__init__.py", "")
        .write(
            "app/net/client.py",
            "import requests\n\n\ndef fetch(url: str) -> str:\n    return requests.get(url, timeout=5).text\n\n\n\
             def head(url: str) -> int:\n    return requests.head(url, timeout=5).status_code\n\n\n\
             def post(url: str) -> int:\n    return requests.post(url, timeout=5).status_code\n",
        )
        .write(
            "app/fs.py",
            "from pathlib import Path\n\n\ndef load_a(p: Path) -> str:\n    return p.read_text()\n\n\n\
             def load_b(p: Path) -> bytes:\n    return p.read_bytes()\n\n\n\
             def save_a(p: Path, s: str) -> int:\n    return p.write_text(s)\n",
        )
        .write("only/sub/a.py", "def a() -> int:\n    return 1\n")
        .write("only/sub/b.py", "def b() -> int:\n    return 2\n")
        .write("blind/__init__.py", "")
        .write(
            "blind/db.py",
            "import sqlite3\n\n\ndef q(c: sqlite3.Connection) -> None:\n    c.execute(\"SELECT 1\")\n",
        )
        .write(
            "blind/core.py",
            "import stripe\n\n\ndef f0() -> None:\n    stripe.a()\n\n\n\
             def f1() -> None:\n    stripe.b()\n\n\n\
             def f2() -> None:\n    stripe.c()\n",
        )
        .write("app/domain/__init__.py", "")
        .write(
            "app/domain/orders.py",
            "import stripe\n\n\ndef price(x: int) -> int:\n    return x * 2\n\n\n\
             def tax(x: int) -> int:\n    return x // 10\n\n\n\
             def charge(x: int) -> None:\n    stripe.Charge.create(amount=x)\n",
        )
        .write(
            "app/domain/test_orders.py",
            "import requests\nimport sqlite3\n\n\ndef test_smoke(c: sqlite3.Connection) -> None:\n    \
             c.execute(\"SELECT 1\")\n    requests.get(\"https://example.com\", timeout=1)\n",
        )
        .write("app/legacy/__init__.py", "")
        .write(
            "app/legacy/export.py",
            "import sqlite3\n\n\ndef dump(c: sqlite3.Connection) -> None:\n    c.execute(\"SELECT 1\")\n\n\n\
             def fmt(x: int) -> str:\n    return str(x)\n",
        );

    let report = recommend_json(&p, &["--all"]);
    let boundaries = contracts_of(&report, "effect-boundaries");
    let by_forbid = |token: &str| {
        boundaries
            .iter()
            .copied()
            .find(|c| c["entry"]["forbid"] == json!([token]))
            .unwrap_or_else(|| panic!("missing {token} boundary in {boundaries:#?}"))
    };

    // Clean 100%-concentrated network wall stays high-confidence & ready despite uncatalogued
    // `stripe`. Because `app.domain.test_orders` lives inside `app`, positive scopes are emitted
    // without test exclusions so `unused-allowances = "error"` passes cleanly.
    let net = by_forbid("blocking-net");
    assert_eq!(net["confidence"], json!("high"), "{net:#}");
    assert_eq!(net["ready"], json!(true), "{net:#}");
    let net_scopes = net["entry"]["scopes"].as_array().unwrap();
    let net_mods = net_scopes[0]["modules"].as_array().unwrap();
    assert!(net_mods.contains(&json!("app.domain.orders")), "{net:#}");
    assert!(
        !net_mods.contains(&json!("app.domain.test_orders")),
        "{net:#}"
    );
    assert!(net["entry"].get("exclude").is_none(), "{net:#}");

    // Clean 100%-concentrated filesystem wall (single-file owner `app.fs`) is high & ready.
    let fs = by_forbid("blocking-fs");
    assert_eq!(fs["confidence"], json!("high"), "{fs:#}");
    assert_eq!(fs["ready"], json!(true), "{fs:#}");
    assert!(fs["entry"].get("exclude").is_none(), "{fs:#}");

    // Concentrated DB wall with 10/11 (90.9%) in `app.db` and 1 outlier in `app.legacy.export.dump`
    // is surfaced at medium confidence (`ready = false`) with only the real outlier excluded.
    let db = by_forbid("blocking-db");
    assert_eq!(db["confidence"], json!("medium"), "{db:#}");
    assert_eq!(db["ready"], json!(false), "{db:#}");
    assert_eq!(db["entry"]["exclude"], json!(["app.legacy.export.dump"]));
    assert!(
        db["caveats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str().unwrap().contains("app.legacy.export.dump")),
        "{db:#}"
    );

    // Applying the proposed block checks cleanly with 0 EFF201 reports; adding a network call in
    // `app.domain` triggers EFF201.
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    );
    let after = checked(&p, &[]);
    assert!(
        after.iter().all(|d| d["rule_code"] != "EFF201"),
        "{after:#?}\n{block}"
    );
    p.write(
        "app/domain/orders.py",
        "import requests\n\n\ndef price(x: int) -> int:\n    requests.get(\"https://example.com\", timeout=1)\n    return x * 2\n",
    );
    let violated = checked(&p, &[]);
    assert!(
        violated.iter().any(|d| d["rule_code"] == "EFF201"),
        "{violated:#?}"
    );
}

#[test]
fn import_boundaries_propose_clean_acyclic_layers_and_surface_reverse_outliers() {
    let p = Project::new("recommend_import_layers");
    p.write("pyproject.toml", "[project]\nname = \"t\"\n")
        // Clean 3-layer DAG under `svc` with two sibling leaf subpackages (`domain`, `utils`)
        // sharing the exact same upper layers (`service`, `web`).
        .write("svc/__init__.py", "")
        .write("svc/domain/__init__.py", "")
        .write("svc/domain/models.py", "class Item:\n    pass\n")
        .write(
            "svc/domain/test_models.py",
            "from svc.web.views import render\n\n\ndef test_render() -> None:\n    assert render() is not None\n",
        )
        .write("svc/utils/__init__.py", "")
        .write("svc/utils/fmt.py", "def fmt(s: str) -> str:\n    return s.strip()\n")
        .write("svc/service/__init__.py", "")
        .write(
            "svc/service/orders.py",
            "from svc.domain.models import Item\nfrom svc.utils.fmt import fmt\n\n\n\
             def build() -> tuple[Item, str]:\n    return Item(), fmt(\"ok\")\n",
        )
        .write("svc/web/__init__.py", "")
        .write(
            "svc/web/views.py",
            "import importlib\nfrom typing import TYPE_CHECKING\nfrom svc import domain\n\
             from svc.domain.models import Item\nfrom svc.service.orders import build\n\n\
             if TYPE_CHECKING:\n    from svc.utils import fmt\n\n\n\
             def render(flag: bool = True) -> tuple[Item, str]:\n    _ = domain\n    \
             importlib.import_module(\"svc.domain\" if flag else \"svc.utils\")\n    return build()\n",
        )
        // Near-clean 2-subpackage cycle under `cyc` with 4 forward imports (`web -> core`) and
        // 1 reverse outlier (`core.legacy -> web.a`).
        .write("cyc/__init__.py", "")
        .write("cyc/core/__init__.py", "")
        .write("cyc/core/models.py", "class Core:\n    pass\n")
        .write(
            "cyc/core/legacy.py",
            "from cyc.web.a import helper\n\n\ndef old() -> int:\n    return helper()\n",
        )
        .write("cyc/web/__init__.py", "")
        .write("cyc/web/a.py", "from cyc.core.models import Core\n\n\ndef helper() -> int:\n    return int(Core() is not None)\n")
        .write("cyc/web/b.py", "from cyc.core.models import Core\n\n\ndef b() -> Core:\n    return Core()\n")
        .write("cyc/web/c.py", "from cyc.core.models import Core\n\n\ndef c() -> Core:\n    return Core()\n")
        .write("cyc/web/d.py", "from cyc.core.models import Core\n\n\ndef d() -> Core:\n    return Core()\n");

    let report = recommend_json(&p, &["--all"]);
    let imports = contracts_of(&report, "import-boundaries");
    let svc_domain = imports
        .iter()
        .copied()
        .find(|c| {
            c["entry"]["importers"]
                .as_array()
                .unwrap()
                .contains(&json!("svc.domain.models"))
        })
        .unwrap_or_else(|| panic!("missing svc.domain layer in {imports:#?}"));
    assert_eq!(svc_domain["confidence"], json!("high"), "{svc_domain:#}");
    assert_eq!(svc_domain["ready"], json!(true), "{svc_domain:#}");
    assert_eq!(
        svc_domain["entry"]["forbid-imports"],
        json!(["svc.service.*", "svc.web.*"])
    );
    assert!(
        svc_domain["entry"].get("exclude").is_none(),
        "test modules must stay outside positive importers rather than adding unused exclusions: {svc_domain:#}"
    );

    let cyc_core = imports
        .iter()
        .copied()
        .find(|c| c["entry"]["importers"] == json!(["cyc.core.*"]))
        .unwrap_or_else(|| panic!("missing cyc.core near-clean layer in {imports:#?}"));
    assert_eq!(cyc_core["confidence"], json!("medium"), "{cyc_core:#}");
    assert_eq!(cyc_core["ready"], json!(false), "{cyc_core:#}");
    assert_eq!(cyc_core["entry"]["forbid-imports"], json!(["cyc.web.*"]));
    assert_eq!(
        cyc_core["entry"]["exclude"],
        json!([{"importer": "cyc.core.legacy", "imported": "cyc.web.a"}])
    );
    assert!(
        cyc_core["caveats"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c.as_str().unwrap().contains("cyc.core.legacy -> cyc.web.a")),
        "{cyc_core:#}"
    );

    // Text output renders the import-boundaries section and takeaway cleanly, qualifying the
    // excluded reverse-edge outlier rather than calling a cycle clean.
    let (code, text, err) = p.heki(&["recommend"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        text.contains("import-boundaries")
            && text.contains("upper layer(s)")
            && text.contains("1 excluded reverse-edge import(s)"),
        "{text}"
    );

    // Ignoring `IMP201` suppresses `import-boundaries` proposals and adds the ignored note.
    let ignored = recommend_json(&p, &["--ignore", "IMP201"]);
    assert!(contracts_of(&ignored, "import-boundaries").is_empty());
    assert!(
        ignored["notes"].as_array().unwrap().iter().any(|n| n
            == "the configuration ignores IMP201, so no import-boundaries contract is proposed"),
        "{ignored:#}"
    );

    // Applying the proposed config passes `heki check` cleanly and re-running `recommend`
    // proposes no duplicate for the already-declared layers.
    let block = report["config_toml"].as_str().unwrap();
    p.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block),
    );
    let after = checked(&p, &[]);
    assert!(
        after.iter().all(|d| d["rule_code"] != "IMP201"),
        "{after:#?}\n{block}"
    );
    let second = recommend_json(&p, &["--all"]);
    assert!(
        contracts_of(&second, "import-boundaries").is_empty(),
        "{second:#}"
    );
    p.write(
        "svc/domain/models.py",
        "from svc.web.views import render\n\n\nclass Item:\n    pass\n",
    );
    let violated = checked(&p, &[]);
    let imp = violated
        .iter()
        .find(|d| d["rule_code"] == "IMP201")
        .unwrap_or_else(|| panic!("expected IMP201 in {violated:#?}"));
    assert_eq!(imp["certainty"], json!("exact"), "{imp:#}");
}

#[test]
fn import_boundaries_respect_inherited_defaults_unused_allowances_existing_coverage_and_unspellable_tests()
 {
    // 1. Inherited `unresolved = "report"` + `unused-allowances = "error"` with a clean test file
    // and an unresolved dynamic import in `app.core`: candidate downgrades to medium, sets
    // `unresolved = "ignore"`, omits test exclusions, and passes `heki check` cleanly once applied.
    let p1 = Project::new("recommend_import_defaults_unresolved_and_unused");
    let cfg1 = "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\nunresolved = \"report\"\nunused-allowances = \"error\"\n";
    p1.write("pyproject.toml", cfg1)
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write(
            "app/core/models.py",
            "import importlib\n\n\ndef load(name: str) -> object:\n    return importlib.import_module(name)\n",
        )
        .write("app/core/test_models.py", "def test_ok() -> None:\n    assert True\n")
        .write("app/core/test_[id].py", "from app.web.views import home\n\n\ndef test_br() -> None:\n    assert home() == 1\n")
        .write("app/web/__init__.py", "")
        .write(
            "app/web/views.py",
            "from app.core.models import load\n\n\ndef home() -> int:\n    _ = load\n    return 1\n",
        );
    let r1 = recommend_json(&p1, &["--all"]);
    let imports1 = contracts_of(&r1, "import-boundaries");
    assert_eq!(imports1.len(), 1, "{imports1:#?}");
    assert_eq!(imports1[0]["confidence"], json!("medium"), "{imports1:#?}");
    assert_eq!(imports1[0]["ready"], json!(false), "{imports1:#?}");
    assert_eq!(
        imports1[0]["entry"]["unresolved"],
        json!("ignore"),
        "{imports1:#?}"
    );
    let block1 = r1["config_toml"].as_str().unwrap();
    p1.write("pyproject.toml", &applied(cfg1, block1));
    let (code, out, err) = p1.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 0, "{out}\n{err}\n{block1}");

    // 2. Inherited `allow-imports = ["<project>"]` neutralizes the proposed layer boundary so
    // `recommend` does not advertise an unenforceable wall.
    let p2 = Project::new("recommend_import_neutralized_by_defaults");
    p2.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\nallow-imports = [\"<project>\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/models.py", "class Item:\n    pass\n")
    .write("app/web/__init__.py", "")
    .write("app/web/views.py", "from app.core.models import Item\n");
    let r2 = recommend_json(&p2, &["--all"]);
    assert!(
        contracts_of(&r2, "import-boundaries").is_empty(),
        "neutralized boundary must not be proposed: {r2:#}"
    );

    // 3. Existing `forbid-imports = ["app.db.*"]` + `allow-imports = ["<stdlib>"]` does NOT forbid
    // `app.web.*`, so `app.core -> app.web` is still proposed; meanwhile `from app import core`
    // where `app/__init__.py` binds `core = 42` does NOT invent a definite `app.web -> app.core` edge.
    let p3 = Project::new("recommend_import_existing_partial_and_ambiguous_submod");
    p3.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"no-db\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.db.*\"]\nallow-imports = [\"<stdlib>\"]\n",
    )
    .write("app/__init__.py", "core = 42\n")
    .write("app/core/__init__.py", "")
    .write("app/core/models.py", "class Item:\n    pass\n")
    .write("app/db/__init__.py", "")
    .write("app/db/repo.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write("app/web/views.py", "from app import core\n\n\ndef show() -> int:\n    return core\n");
    // Ambiguous `from app import core` alone produces no layer proposal.
    let r3_ambig = recommend_json(&p3, &["--all"]);
    assert!(
        contracts_of(&r3_ambig, "import-boundaries").is_empty(),
        "ambiguous PackageOrSubmodule must not invent a layer edge: {r3_ambig:#}"
    );
    // Adding a definite `from app.core.models import Item` DOES propose `app.core -> app.web`
    // even though the existing contract on `app.core.*` has `allow-imports = ["<stdlib>"]`.
    p3.write(
        "app/web/views.py",
        "from app.core.models import Item\n\n\ndef show() -> Item:\n    return Item()\n",
    );
    let r3_real = recommend_json(&p3, &["--all"]);
    assert!(
        contracts_of(&r3_real, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "partial existing contract must not suppress app.core -> app.web: {r3_real:#}"
    );

    // 4. Concentrated effect wall discloses uncatalogued calls in a guarded module body (`<module>`)
    // and keeps unspellable test files outside wildcard scopes.
    let p4 = Project::new("recommend_concentrated_body_unseen_and_unspellable_test");
    p4.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "import stripe\n\nstripe.Charge.create(amount=1)\n")
        .write("app/fs/__init__.py", "")
        .write(
            "app/fs/io.py",
            "from pathlib import Path\n\n\ndef read() -> str:\n    return Path(\"x\").read_text()\n",
        )
        .write("app/core/__init__.py", "")
        .write(
            "app/core/m.py",
            "def f1(x: int) -> int:\n    return x + 1\n\n\n\
             def f2(x: int) -> int:\n    return x + 2\n\n\n\
             def f3(x: int) -> int:\n    return x + 3\n",
        )
        .write(
            "app/test_[id].py",
            "from pathlib import Path\n\n\ndef test_io() -> str:\n    return Path(\"y\").read_text()\n",
        );
    let r4 = recommend_json(&p4, &["--all"]);
    let fs = contracts_of(&r4, "effect-boundaries")
        .into_iter()
        .find(|c| c["entry"]["forbid"] == json!(["blocking-fs"]))
        .unwrap_or_else(|| panic!("missing blocking-fs wall in {r4:#}"));
    assert!(
        fs["evidence"]["unseen"]["count"].as_u64().unwrap() >= 1,
        "unseen call in guarded app.<module> must be disclosed: {fs:#}"
    );
    let block4 = r4["config_toml"].as_str().unwrap();
    p4.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block4),
    );
    let (code, out, err) = p4.heki(&["check", "--output-format", "concise"]);
    assert_eq!(
        code, 0,
        "unspellable test file must not trip EFF201:\n{out}\n{err}\n{block4}"
    );
}

#[test]
fn recommend_audits_unused_default_allowances_effective_excludes_imp202_selection_and_exact_layer_edges()
 {
    // 1. Inherited `allow-imports = ["<stdlib>"]` + `unused-allowances = "error"` would fail
    // `heki check`, so the candidate is rejected instead of advertised as ready.
    let p1 = Project::new("recommend_import_unused_default_allowance_rejected");
    p1.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\n\
         allow-imports = [\"<stdlib>\"]\nunused-allowances = \"error\"\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/models.py", "class Item:\n    pass\n")
    .write("app/web/__init__.py", "")
    .write("app/web/views.py", "from app.core.models import Item\n");
    let r1 = recommend_json(&p1, &["--all"]);
    assert!(
        contracts_of(&r1, "import-boundaries").is_empty(),
        "unused default allowance under error policy must reject boundary: {r1:#}"
    );

    // 2. Inherited `effect-boundaries-defaults.exclude = ["app.model"]` neutralizes the only
    // guarded functions in `app.model`, so no empty blocking-net wall is proposed.
    let p2 = Project::new("recommend_effect_default_exclude_neutralizes_wall");
    p2.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.effect-boundaries-defaults]\nexclude = [\"app.model\"]\n",
    )
    .write("app/__init__.py", "")
    .write(
        "app/net.py",
        "import requests\n\n\ndef fetch() -> None:\n    requests.get(\"https://example.com\", timeout=1)\n",
    )
    .write(
        "app/model.py",
        "def a() -> int:\n    return 1\n\n\ndef b() -> int:\n    return 2\n\n\ndef c() -> int:\n    return 3\n",
    )
    .write("app/test_smoke.py", "def test_ok() -> None:\n    assert True\n");
    let r2 = recommend_json(&p2, &["--all"]);
    assert!(
        contracts_of(&r2, "effect-boundaries").is_empty(),
        "default-excluded functions must not qualify a concentrated wall: {r2:#}"
    );

    // 3. `[lint] select = ["EFF101"]` + `[import-boundaries-defaults] unresolved = "report"`
    // emits `IMP202` alongside `IMP201` in `extend-select` when a clean import boundary inherits
    // report mode.
    let p3 = Project::new("recommend_import_selects_imp202_on_default_report");
    let cfg3 = "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\nunresolved = \"report\"\n\n\
                [tool.heki.lint]\nselect = [\"EFF101\"]\n";
    p3.write("pyproject.toml", cfg3)
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/models.py", "class Item:\n    pass\n")
        .write("app/web/__init__.py", "")
        .write("app/web/views.py", "from app.core.models import Item\n");
    let r3 = recommend_json(&p3, &["--all"]);
    let block3 = r3["config_toml"].as_str().unwrap();
    assert!(
        block3.contains("\"IMP201\"") && block3.contains("\"IMP202\""),
        "expected both IMP201 and IMP202 in extend-select:\n{block3}"
    );
    let merged3 = format!("{cfg3}\n{}", block3.replace("[tool.heki.lint]\n", ""));
    p3.write("pyproject.toml", &merged3);
    let (code, out, err) = p3.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 0, "{out}\n{err}\n{block3}");
    assert!(
        !err.contains("IMP202"),
        "applied config must run IMP202 cleanly:\n{err}"
    );

    // 4. Existing contract forbidding only `app.web` (not `app.web.views`) does NOT suppress the
    // `app.web.*` layer proposal, and applying a near-clean cycle boundary with an excluded pair
    // does NOT propose a duplicate `(2)` boundary on re-run.
    let p4 = Project::new("recommend_import_full_upper_coverage_and_no_dup_outlier");
    p4.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"root-only\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.web\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/models.py", "class Item:\n    pass\n")
    .write("app/web/__init__.py", "")
    .write("app/web/views.py", "from app.core.models import Item\n");
    let r4 = recommend_json(&p4, &["--all"]);
    assert!(
        contracts_of(&r4, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "root-only forbid must not suppress app.web.* proposal: {r4:#}"
    );
    let p5 = Project::new("recommend_import_outlier_no_duplicate_on_rerun");
    p5.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/model.py", "X = 1\n")
        .write("app/core/legacy.py", "import app.web\n")
        .write("app/web/__init__.py", "")
        .write("app/web/a.py", "from app.core.model import X\n")
        .write("app/web/b.py", "from app.core.model import X\n")
        .write("app/web/c.py", "from app.core.model import X\n");
    let r5_first = recommend_json(&p5, &["--all"]);
    assert_eq!(
        contracts_of(&r5_first, "import-boundaries").len(),
        1,
        "{r5_first:#}"
    );
    let block5 = r5_first["config_toml"].as_str().unwrap();
    p5.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block5),
    );
    let r5_second = recommend_json(&p5, &["--all"]);
    assert!(
        contracts_of(&r5_second, "import-boundaries").is_empty(),
        "re-running recommend after applying outlier boundary must not propose duplicate: {r5_second:#}"
    );

    // 5. Conditional `Target::AnyOf` (`importlib.import_module("app.core.model" if TYPE_CHECKING else "json")`)
    // and non-production target (`app.core.test_helper`) do NOT count as definite layer edges.
    let p6 = Project::new("recommend_import_no_anyof_or_test_target_edge");
    p6.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/model.py", "X = 1\n")
        .write("app/core/test_helper.py", "HELPER = 2\n")
        .write("app/web/__init__.py", "")
        .write(
            "app/web/views.py",
            "import importlib\nfrom typing import TYPE_CHECKING\nfrom app.core.test_helper import HELPER\n\n\n\
             def run() -> object:\n    _ = HELPER\n    return importlib.import_module(\"app.core.model\" if TYPE_CHECKING else \"json\")\n",
        );
    let r6 = recommend_json(&p6, &["--all"]);
    assert!(
        contracts_of(&r6, "import-boundaries").is_empty(),
        "Target::AnyOf and test_helper target must not create definite layer edges: {r6:#}"
    );

    // 6. Empty `__init__.pyi` stub package is skipped in explicit positive scopes, and evidence
    // counts only actually guarded modules (`app.core.m`, not empty `app.core`).
    let p7 = Project::new("recommend_empty_stub_init_pyi_and_guarded_evidence");
    p7.write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/core/__init__.pyi", "")
        .write("app/core/m.py", "X = 1\n")
        .write(
            "app/core/test_m.py",
            "def test_ok() -> None:\n    assert True\n",
        )
        .write("app/web/__init__.py", "")
        .write("app/web/v.py", "from app.core.m import X\n");
    let r7 = recommend_json(&p7, &["--all"]);
    let imports7 = contracts_of(&r7, "import-boundaries");
    assert_eq!(imports7.len(), 1, "{imports7:#?}");
    assert_eq!(imports7[0]["entry"]["importers"], json!(["app.core.m"]));
    assert_eq!(imports7[0]["evidence"]["modules"]["count"], json!(1));
    let block7 = r7["config_toml"].as_str().unwrap();
    p7.write(
        "pyproject.toml",
        &applied("[project]\nname = \"t\"\n", block7),
    );
    let (code, out, err) = p7.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code, 0, "{out}\n{err}\n{block7}");

    // 7. `unmatched-contract-entries = "error"` + `[import-boundaries-defaults] exclude = ["app.missing"]`
    // rejects newly failing tables instead of advertising a ready wall that breaks `heki check`.
    let p8 = Project::new("recommend_unmatched_default_entry_rejected");
    p8.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"error\"\n\n\
         [tool.heki.import-boundaries-defaults]\nexclude = [\"app.missing\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/m.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write("app/web/v.py", "from app.core.m import X\n");
    let r8 = recommend_json(&p8, &["--all"]);
    assert!(
        contracts_of(&r8, "import-boundaries").is_empty(),
        "unmatched default exclude under error policy must reject boundary: {r8:#}"
    );

    // 8. Effective-policy comparison on re-run with `[import-boundaries-defaults] allow-imports = ["app.web.b"]`
    // does NOT propose a duplicate `(2)` boundary, and `relative-imports = ["app.web.*"]` does NOT
    // count as a full import ban.
    let p9 = Project::new("recommend_effective_policy_no_dup_and_relative_not_ban");
    let cfg9 = "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\nallow-imports = [\"app.web.b\"]\n";
    p9.write("pyproject.toml", cfg9)
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/a.py", "X = 1\n")
        .write("app/web/__init__.py", "")
        .write("app/web/a.py", "from app.core.a import X\n")
        .write("app/web/b.py", "from app.core.a import X\n");
    let r9 = recommend_json(&p9, &["--all"]);
    assert_eq!(contracts_of(&r9, "import-boundaries").len(), 1, "{r9:#}");
    let block9 = r9["config_toml"].as_str().unwrap();
    p9.write("pyproject.toml", &applied(cfg9, block9));
    let r9_again = recommend_json(&p9, &["--all"]);
    assert!(
        contracts_of(&r9_again, "import-boundaries").is_empty(),
        "re-running with default allow-imports must not duplicate boundary: {r9_again:#}"
    );
    // Relative-only restriction in existing contract does not cover a full layer ban.
    let p10 = Project::new("recommend_relative_imports_does_not_cover_full_ban");
    p10.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"rel\"\n\
         importers = [\"app.core.*\"]\nrelative-imports = [\"app.web.*\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write("app/web/b.py", "from app.core.a import X\n");
    let r10 = recommend_json(&p10, &["--all"]);
    assert!(
        contracts_of(&r10, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "relative-imports alone must not suppress full layer ban: {r10:#}"
    );

    // 9. When `[lint] ignore = ["IMP202"]` and `[import-boundaries-defaults] unresolved = "report"`
    // coexist, proposed import boundaries explicitly set `unresolved = "ignore"` so `heki check`
    // emits no warning about IMP202 being ignored.
    let p11 = Project::new("recommend_import_overrides_unresolved_when_imp202_ignored");
    let cfg11 = "[project]\nname = \"t\"\n\n[tool.heki.lint]\nignore = [\"IMP202\"]\n\n\
                 [tool.heki.import-boundaries-defaults]\nunresolved = \"report\"\n";
    p11.write("pyproject.toml", cfg11)
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/a.py", "X = 1\n")
        .write("app/web/__init__.py", "")
        .write("app/web/b.py", "from app.core.a import X\n");
    let r11 = recommend_json(&p11, &["--all"]);
    let imports11 = contracts_of(&r11, "import-boundaries");
    assert_eq!(imports11.len(), 1, "{imports11:#?}");
    assert_eq!(
        imports11[0]["entry"]["unresolved"],
        json!("ignore"),
        "{imports11:#?}"
    );

    // 10. Existing `reach = "import-time"` contract (permits imports inside functions) and
    // named `allow-imports = ["app.web.v.render"]` exception do NOT suppress a full statement-level
    // layer boundary.
    let p12 = Project::new("recommend_import_time_and_named_allow_do_not_cover_full_layer");
    p12.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"import-time-only\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.web.*\"]\nreach = \"import-time\"\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write(
        "app/web/v.py",
        "from app.core.a import X\n\ndef render() -> int:\n    return X\n",
    );
    let r12 = recommend_json(&p12, &["--all"]);
    assert!(
        contracts_of(&r12, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "import-time-only contract must not suppress statement-level layer ban: {r12:#}"
    );

    let p13 = Project::new("recommend_named_allow_does_not_cover_full_layer");
    p13.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"named-allow\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.web.*\"]\n\
         allow-imports = [\"app.web.v.render\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write(
        "app/web/v.py",
        "from app.core.a import X\n\ndef render() -> int:\n    return X\n",
    );
    let r13 = recommend_json(&p13, &["--all"]);
    assert!(
        contracts_of(&r13, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "named allow-imports exception must not suppress full layer ban: {r13:#}"
    );

    // 11. Named `exclude` pair (`{ importer = "app.core.a", imported = "app.web.v.render" }`)
    // does NOT suppress a full layer boundary either.
    let p14 = Project::new("recommend_named_exclude_pair_does_not_cover_full_layer");
    p14.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[[tool.heki.import-boundaries]]\nname = \"named-excl\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.web.*\"]\n\
         exclude = [{ importer = \"app.core.a\", imported = \"app.web.v.render\" }]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write(
        "app/web/v.py",
        "from app.core.a import X\n\ndef render() -> int:\n    return X\n",
    );
    let r14 = recommend_json(&p14, &["--all"]);
    assert!(
        contracts_of(&r14, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "named exclude pair must not suppress full layer ban: {r14:#}"
    );

    // 12. `per-file-ignores` ignoring IMP201 on the lower layer or EFF201 on guarded modules
    // prevents proposing unenforceable contracts; nested helpers inside an excluded outlier
    // function are not counted as guarded evidence.
    let p15 = Project::new("recommend_per_file_ignores_and_nested_outlier_helpers");
    p15.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.lint.per-file-ignores]\n\
         \"app/core/**\" = [\"IMP201\"]\n\"app/biz/**\" = [\"EFF201\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write("app/web/v.py", "from app.core.a import X\n")
    .write("app/net/__init__.py", "")
    .write(
        "app/net/client.py",
        "import requests\n\n\
         def n1(): return requests.get(\"https://a\")\n\
         def n2(): return requests.get(\"https://a\")\n\
         def n3(): return requests.get(\"https://a\")\n\
         def n4(): return requests.get(\"https://a\")\n\
         def n5(): return requests.get(\"https://a\")\n\
         def n6(): return requests.get(\"https://a\")\n\
         def n7(): return requests.get(\"https://a\")\n\
         def n8(): return requests.get(\"https://a\")\n\
         def n9(): return requests.get(\"https://a\")\n\
         def n10(): return requests.get(\"https://a\")\n",
    )
    .write("app/biz/__init__.py", "")
    .write(
        "app/biz/work.py",
        "def w1(): return 1\ndef w2(): return 2\ndef w3(): return 3\n",
    )
    .write("app/legacy/__init__.py", "")
    .write(
        "app/legacy/old.py",
        "import requests\n\n\
         def old():\n\
         \x20   def h1(): return 1\n\
         \x20   def h2(): return 2\n\
         \x20   def h3(): return 3\n\
         \x20   return requests.get(\"https://a\"), h1(), h2(), h3()\n",
    );
    let r15 = recommend_json(&p15, &["--all"]);
    assert!(
        contracts_of(&r15, "import-boundaries").is_empty(),
        "IMP201 per-file-ignores on lower layer must suppress layer boundary: {r15:#}"
    );
    assert!(
        contracts_of(&r15, "effect-boundaries")
            .iter()
            .all(|c| c["entry"]["forbid"] != json!(["blocking-net"])),
        "EFF201 per-file-ignores and excluded nested helpers must suppress blocking-net wall: {r15:#}"
    );

    // 13. Inherited function-table `exclude` and `allow-calls = ["*"]` neutralize concentrated
    // effect boundaries; unequal named `allow-imports` sets do not suppress stricter layer walls.
    let p16 = Project::new("recommend_inherited_table_exclude_and_allow_calls_neutralize_wall");
    p16.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.effect-boundaries-defaults]\n\
         exclude = [{ modules = [\"app.model\"] }]\n",
    )
    .write("app/__init__.py", "")
    .write(
        "app/model.py",
        "def a(): return 1\ndef b(): return 2\ndef c(): return 3\n",
    )
    .write("app/net/__init__.py", "")
    .write(
        "app/net/client.py",
        "import requests\n\ndef fetch(): return requests.get(\"https://a\")\n",
    )
    .write("app/tests/__init__.py", "")
    .write("app/tests/test_item.py", "def test_a(): pass\n");
    let r16 = recommend_json(&p16, &["--all"]);
    assert!(
        contracts_of(&r16, "effect-boundaries")
            .iter()
            .all(|c| c["entry"]["forbid"] != json!(["blocking-net"])),
        "inherited table exclude must remove excluded functions from evidence: {r16:#}"
    );

    let p17 = Project::new("recommend_inherited_allow_calls_wildcard_neutralizes_wall");
    p17.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.effect-boundaries-defaults]\n\
         allow-calls = [\"*\"]\n",
    )
    .write("app/__init__.py", "")
    .write(
        "app/model.py",
        "def a(): return 1\ndef b(): return 2\ndef c(): return 3\n",
    )
    .write("app/net/__init__.py", "")
    .write(
        "app/net/client.py",
        "import requests\n\ndef fetch(): return requests.get(\"https://a\")\n",
    );
    let r17 = recommend_json(&p17, &["--all"]);
    assert!(
        contracts_of(&r17, "effect-boundaries")
            .iter()
            .all(|c| c["entry"]["forbid"] != json!(["blocking-net"])),
        "inherited allow-calls = ['*'] must reject neutralized wall: {r17:#}"
    );

    let p18 = Project::new("recommend_unequal_named_allow_sets_do_not_suppress_stricter_layer");
    p18.write(
        "pyproject.toml",
        "[project]\nname = \"t\"\n\n[tool.heki.import-boundaries-defaults]\n\
         allow-imports = [\"app.web.v.bar\"]\n\n\
         [[tool.heki.import-boundaries]]\nname = \"wider-existing\"\n\
         importers = [\"app.core.*\"]\nforbid-imports = [\"app.web.*\"]\n\
         allow-imports = [\"app.web.v.foo\", \"app.web.v.bar\"]\n",
    )
    .write("app/__init__.py", "")
    .write("app/core/__init__.py", "")
    .write("app/core/a.py", "X = 1\n")
    .write("app/web/__init__.py", "")
    .write(
        "app/web/v.py",
        "from app.core.a import X\n\ndef foo() -> int:\n    return X\n\ndef bar() -> int:\n    return X\n",
    );
    let r18 = recommend_json(&p18, &["--all"]);
    assert!(
        contracts_of(&r18, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "wider existing named allow-imports must not suppress stricter layer boundary: {r18:#}"
    );
}

#[test]
fn recommend_layers_and_walls_cover_unresolved_imports_unmatched_pairs_cycles_and_probes() {
    // 1. Dynamic `importlib.import_module(name)` in a proposed lower layer triggers IMP202 during
    // trial: downgraded to medium with `unresolved = "ignore"` (omitted unless defaults set
    // `unresolved = "report"`).
    for (suffix, defaults, expect_explicit_ignore) in [
        ("default", "", false),
        (
            "report_default",
            "\n[tool.heki.import-boundaries-defaults]\nunresolved = \"report\"\n",
            true,
        ),
    ] {
        let p = Project::new(&format!("recommend_layer_unresolved_{suffix}"));
        p.write("pyproject.toml", &format!("[project]\nname = \"t\"\n{defaults}"))
            .write("app/__init__.py", "")
            .write("app/core/__init__.py", "")
            .write(
                "app/core/loader.py",
                "import importlib\n\n\ndef load(name: str) -> object:\n    return importlib.import_module(name)\n",
            )
            .write("app/web/__init__.py", "")
            .write(
                "app/web/v.py",
                "from app.core.loader import load\n\n\ndef run(n: str) -> object:\n    return load(n)\n",
            );
        let report = recommend_json(&p, &["--all"]);
        let imp = contracts_of(&report, "import-boundaries");
        assert_eq!(imp.len(), 1, "{suffix}: {report:#}");
        assert_eq!(imp[0]["confidence"], "medium", "{suffix}: {imp:#?}");
        assert_eq!(
            imp[0]["entry"].get("unresolved").and_then(Value::as_str),
            expect_explicit_ignore.then_some("ignore"),
            "{suffix}: {imp:#?}"
        );
    }

    // 2. Unmatched pair exclusion with `unmatched-contract-entries = "warn"` does not reject
    // unrelated recommended contracts.
    let p_warn = Project::new("recommend_unmatched_pair_warn_mode");
    p_warn
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nunmatched-contract-entries = \"warning\"\n\n\
             [[tool.heki.import-boundaries]]\nname = \"stale\"\nimporters = [\"app.other.*\"]\n\
             forbid-imports = [\"app.web.*\"]\n\
             exclude = [\"app.other.missing\", { importer = \"app.other.missing\", imported = \"app.web.missing\" }]\n",
        )
        .write("app/__init__.py", "")
        .write("app/core/__init__.py", "")
        .write("app/core/a.py", "X = 1\n")
        .write("app/other/__init__.py", "")
        .write("app/other/o.py", "Y = 2\n")
        .write("app/web/__init__.py", "")
        .write("app/web/v.py", "from app.core.a import X\n");
    let (code_warn, _, err_warn) = p_warn.heki(&["check"]);
    assert_eq!(code_warn, 0, "{err_warn}");
    let r_warn = recommend_json(&p_warn, &["--all"]);
    assert!(
        contracts_of(&r_warn, "import-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid-imports"] == json!(["app.web.*"])),
        "warn-mode unmatched pair must not block fresh layer boundary: {r_warn:#}"
    );

    // 3. Near-clean SCC with ancestor (`app.cli -> app.web <-> app.core`) extends upper layers;
    // 3-node SCC (`a -> b -> c -> a`) with indirect cycle rejects near-clean; empty `__init__.py`
    // subpackage beside a test file yields no empty importer rule.
    let p_scc = Project::new("recommend_scc_ancestors_indirect_cycle_and_empty_subpkg");
    p_scc
        .write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("app/__init__.py", "")
        .write("app/cli/__init__.py", "")
        .write("app/cli/main.py", "from app.web.a import f1\n")
        .write("app/web/__init__.py", "")
        .write(
            "app/web/a.py",
            "from app.core.m1 import X1\ndef f1(): return X1\n",
        )
        .write("app/web/b.py", "from app.core.m2 import X2\n")
        .write("app/web/c.py", "from app.core.m3 import X3\n")
        .write("app/core/__init__.py", "")
        .write("app/core/m1.py", "X1 = 1\n")
        .write("app/core/m2.py", "X2 = 2\n")
        .write("app/core/m3.py", "X3 = 3\n")
        .write("app/core/legacy.py", "from app.web.a import f1\n")
        // 3-node SCC with indirect path `cyc.low -> cyc.mid -> cyc.high`.
        .write("cyc/__init__.py", "")
        .write("cyc/high/__init__.py", "")
        .write("cyc/high/a.py", "from cyc.low.x import A\n")
        .write("cyc/high/b.py", "from cyc.low.y import B\n")
        .write("cyc/high/c.py", "from cyc.low.z import C\n")
        .write("cyc/high/d.py", "from cyc.low.x import A\n")
        .write("cyc/mid/__init__.py", "")
        .write("cyc/mid/m.py", "from cyc.high.a import A\n")
        .write("cyc/low/__init__.py", "")
        .write("cyc/low/x.py", "A = 1\n")
        .write("cyc/low/y.py", "B = 2\n")
        .write("cyc/low/z.py", "C = 3\n")
        .write(
            "cyc/low/rev.py",
            "from cyc.high.a import A\nfrom cyc.mid.m import A as M\n",
        )
        // Subpackage whose only non-test file is an empty nested `__init__.py` beside a test file.
        .write("empty/__init__.py", "")
        .write("empty/sub/__init__.py", "")
        .write("empty/sub/inner/__init__.py", "")
        .write("empty/sub/test_only.py", "def test_ok(): pass\n")
        .write("empty/top/__init__.py", "")
        .write("empty/top/u.py", "import empty.sub.inner\n");
    let r_scc = recommend_json(&p_scc, &["--all"]);
    let imp_scc = contracts_of(&r_scc, "import-boundaries");
    assert!(
        imp_scc.iter().any(|c| {
            c["entry"]["forbid-imports"] == json!(["app.cli.*", "app.web.*"])
                && c["confidence"] == "medium"
        }),
        "near-clean SCC should include ancestor app.cli.*: {imp_scc:#?}"
    );
    assert!(
        imp_scc
            .iter()
            .all(|c| !c["entry"]["importers"].to_string().contains("cyc.low")
                && !c["entry"]["importers"].to_string().contains("empty.sub")),
        "indirect cycle and empty-only subpkg must not be proposed: {imp_scc:#?}"
    );

    // 4. `allow-calls` probes for db, net, and fs walls, plus all-unseen guarded modules and
    // already-covered concentrated walls.
    for (suffix, allow_calls, import_line, call_line, forbid) in [
        (
            "db",
            "[\"sqlite3.*\", \"psycopg2.*\"]",
            "import sqlite3\n",
            "sqlite3.connect(\":memory:\")",
            "blocking-db",
        ),
        (
            "net",
            "[\"requests.*\", \"httpx.*\"]",
            "import requests\n",
            "requests.get(\"https://a\")",
            "blocking-net",
        ),
        (
            "fs",
            "[\"builtins.open\", \"pathlib.Path.read_text\"]",
            "from pathlib import Path\n",
            "Path(\"x\").read_text()",
            "blocking-fs",
        ),
    ] {
        let p_probe = Project::new(&format!("recommend_wall_probe_{suffix}"));
        p_probe
            .write(
                "pyproject.toml",
                &format!(
                    "[project]\nname = \"t\"\n\n[tool.heki.effect-boundaries-defaults]\n\
                     allow-calls = {allow_calls}\n"
                ),
            )
            .write("app/__init__.py", "")
            .write(
                "app/clean.py",
                "def a(): return 1\ndef b(): return 2\ndef c(): return 3\n",
            )
            .write("app/io/__init__.py", "")
            .write(
                "app/io/work.py",
                &format!("{import_line}\ndef do_io():\n    return {call_line}\n"),
            );
        let r_probe = recommend_json(&p_probe, &["--all"]);
        assert!(
            contracts_of(&r_probe, "effect-boundaries")
                .iter()
                .all(|c| c["entry"]["forbid"] != json!([forbid])),
            "{suffix} probe allow-calls must neutralize {forbid}: {r_probe:#}"
        );
    }

    let p_unseen = Project::new("recommend_wall_all_unseen_and_already_covered");
    p_unseen
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[[tool.heki.effect-boundaries]]\nname = \"existing\"\n\
             scopes = [\"cov.clean.*\"]\nforbid = [\"blocking-db\"]\n",
        )
        // All guarded functions call unseen external code -> rejected by `!eff_seen`.
        .write("unseen/__init__.py", "")
        .write(
            "unseen/clean.py",
            "import mystery\n\ndef a(): return mystery.f()\ndef b(): return mystery.g()\ndef c(): return mystery.h()\n",
        )
        .write("unseen/db/__init__.py", "")
        .write(
            "unseen/db/repo.py",
            "import sqlite3\n\ndef q(c: sqlite3.Connection): c.execute(\"SELECT 1\")\n",
        )
        // Clean functions already covered by `existing` -> rejected by `newly_guarded < 3`.
        .write("cov/__init__.py", "")
        .write("cov/clean/__init__.py", "")
        .write(
            "cov/clean/m.py",
            "def a(): return 1\ndef b(): return 2\ndef c(): return 3\n",
        )
        .write("cov/db/__init__.py", "")
        .write(
            "cov/db/repo.py",
            "import sqlite3\n\ndef q(c: sqlite3.Connection): c.execute(\"SELECT 1\")\n",
        );
    let r_unseen = recommend_json(&p_unseen, &["--all"]);
    assert!(
        contracts_of(&r_unseen, "effect-boundaries")
            .iter()
            .all(|c| c["entry"]["forbid"] != json!(["blocking-db"])),
        "all-unseen and already-covered walls must be skipped: {r_unseen:#}"
    );

    // 5. Observed effect calls not covered by `allow-calls` (`os.listdir` when only `open` and
    // `Path.read_text` are allowed) still keep their wall, and before-hook `from app import core`
    // does not count as definite layer evidence.
    let p_obs = Project::new("recommend_wall_observed_over_probes_and_before_hook_layer");
    p_obs
        .write(
            "pyproject.toml",
            "[project]\nname = \"t\"\n\n[tool.heki.effect-boundaries-defaults]\n\
             allow-calls = [\"builtins.open\", \"pathlib.Path.read_text\"]\n",
        )
        .write("fsapp/__init__.py", "")
        .write(
            "fsapp/clean.py",
            "def a(): return 1\ndef b(): return 2\ndef c(): return 3\n",
        )
        .write("fsapp/io/__init__.py", "")
        .write(
            "fsapp/io/dir.py",
            "import os\n\ndef ls() -> list[str]:\n    return os.listdir(\".\")\n",
        )
        .write("bh_helper.py", "H = 1\n")
        .write(
            "bhapp/__init__.py",
            "import bh_helper\n\n\ndef __getattr__(name: str) -> int:\n    \
             if name == \"core\":\n        return 42\n    raise AttributeError(name)\n",
        )
        .write("bhapp/core/__init__.py", "")
        .write("bhapp/core/m.py", "M = 1\n")
        .write("bhapp/web/__init__.py", "")
        .write("bhapp/web/main.py", "from bhapp import core\n");
    let r_obs = recommend_json(&p_obs, &["--all"]);
    assert!(
        contracts_of(&r_obs, "effect-boundaries")
            .iter()
            .any(|c| c["entry"]["forbid"] == json!(["blocking-fs"])),
        "os.listdir not covered by allow-calls must keep blocking-fs wall: {r_obs:#}"
    );
    assert!(
        contracts_of(&r_obs, "import-boundaries")
            .iter()
            .all(|c| !c["entry"]["importers"].to_string().contains("bhapp.core")),
        "before-hook `from bhapp import core` must not count as definite layer evidence: {r_obs:#}"
    );

    // 6. Generated concentrated wall uses module selectors (`{ modules = ["pkg.*"] }`) so an
    // unrelated fixture named `pkg` in `tests/test_utils.py` calling `requests.get` passes cleanly.
    let p_fix = Project::new("recommend_wall_module_selector_ignores_same_name_fixture");
    p_fix
        .write("pyproject.toml", "[project]\nname = \"t\"\n")
        .write("pkg/__init__.py", "")
        .write("pkg/core/__init__.py", "")
        .write(
            "pkg/core/m.py",
            "def f1(): return 1\ndef f2(): return 2\ndef f3(): return 3\n",
        )
        .write("pkg/net/__init__.py", "")
        .write(
            "pkg/net/c.py",
            "import requests\n\ndef fetch(): return requests.get(\"https://a\")\n",
        )
        .write("tests/__init__.py", "")
        .write(
            "tests/test_utils.py",
            "import requests\n\n\nclass pkg:\n    def helper(self):\n        return requests.get(\"https://a\")\n",
        );
    let r_fix = recommend_json(&p_fix, &["--all"]);
    let fix_block = r_fix["config_toml"].as_str().unwrap();
    assert!(
        fix_block.contains("modules = [\"pkg.*\"]"),
        "expected module selector in generated wall:\n{fix_block}"
    );
    p_fix.write(
        "pyproject.toml",
        &format!("[project]\nname = \"t\"\n\n{fix_block}"),
    );
    let (code_fix, out_fix, err_fix) = p_fix.heki(&["check", "--output-format", "concise"]);
    assert_eq!(code_fix, 0, "{out_fix}\n{err_fix}\n{fix_block}");

    // 7. Concentrated effect walls and near-clean import layers preserve inherited
    // `effect-boundaries-defaults.exclude` and `import-boundaries-defaults.exclude` when they
    // also emit their own exclusions.
    let p_def = Project::new("recommend_wall_and_layer_preserve_defaults_exclude");
    p_def
        .write(
            "pyproject.toml",
            r#"[project]
name = "t"

[tool.heki.effect-boundaries-defaults]
exclude = ["eff.extra.*"]

[tool.heki.import-boundaries-defaults]
exclude = [{ importer = "lay.low.*", imported = "lay.high.*" }]
"#,
        )
        .write("eff/__init__.py", "")
        .write("eff/core/__init__.py", "")
        .write(
            "eff/core/m.py",
            "def f1(): return 1\ndef f2(): return 2\ndef f3(): return 3\n",
        )
        .write("eff/extra/__init__.py", "")
        .write(
            "eff/extra/x.py",
            "import requests\n\ndef extra_call(): return requests.get(\"https://a\")\n",
        )
        .write("eff/net/__init__.py", "")
        .write(
            "eff/net/c.py",
            "import requests\n\ndef fetch(): return requests.get(\"https://a\")\n",
        )
        .write("lay/__init__.py", "")
        .write("lay/high/__init__.py", "")
        .write("lay/high/a.py", "from lay.low.x import A\n")
        .write("lay/high/b.py", "from lay.low.y import B\n")
        .write("lay/high/c.py", "from lay.low.z import C\n")
        .write("lay/high/d.py", "from lay.low.x import A\n")
        .write("lay/low/__init__.py", "")
        .write("lay/low/x.py", "A = 1\n")
        .write("lay/low/y.py", "B = 2\n")
        .write("lay/low/z.py", "C = 3\n")
        .write("lay/low/rev.py", "from lay.high.a import A\n");
    let r_def = recommend_json(&p_def, &["--all"]);
    let eff_walls: Vec<&Value> = contracts_of(&r_def, "effect-boundaries")
        .into_iter()
        .filter(|c| c["entry"]["forbid"] == json!(["blocking-net"]))
        .collect();
    assert_eq!(eff_walls.len(), 1, "{r_def:#}");
    assert!(
        eff_walls[0]["entry"]["exclude"]
            .as_array()
            .is_some_and(|a| {
                a.contains(&json!("eff.extra.*"))
                    && a.iter().any(|e| {
                        e["modules"]
                            .as_array()
                            .is_some_and(|m| m.contains(&json!("eff.net.*")))
                    })
            }),
        "concentrated wall must preserve effect-boundaries-defaults.exclude: {eff_walls:#?}"
    );
    let imp_walls: Vec<&Value> = contracts_of(&r_def, "import-boundaries")
        .into_iter()
        .filter(|c| c["entry"]["importers"] == json!(["lay.low.*"]))
        .collect();
    assert!(
        imp_walls.is_empty(),
        "layer already excluded by import-boundaries-defaults.exclude must not be proposed: {imp_walls:#?}"
    );
}
