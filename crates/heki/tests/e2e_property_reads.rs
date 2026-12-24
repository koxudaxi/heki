//! Property reads end to end through the real binary. Reading `obj.attr` on an instance of a
//! project class whose `attr` is a `@property` / `functools.cached_property` getter runs the
//! getter, so its effects and attribute reads reach the reader: `EFF101` (directly, one helper
//! deeper, `cached_property`, a base-class property read on a subclass instance, overriding
//! properties up to the CHA limit, `super()`), `EFF102` / `EFF103` in loops, `EFF106` under a
//! lock, `MUT101` / `MUT107`, and the `EFF201` / `MUT201` / `MUT203` contracts. No getter runs
//! for untyped receivers, methods and plain attributes sharing a property's name, un-awaited
//! `async` getters, classes outside the project, or properties with a setter (the setter shares
//! the getter's summary). A read runs every getter it can when every class the object may be
//! finds one first, which a union keeps and a class finding no getter, a base heki does not
//! know, `__getattribute__`, or a shadowing class attribute does not. The LSP server re-checks a
//! reader in another file when a getter starts blocking.

mod common;

use common::Project;
use common::lsp::{Lsp, codes, uri};
use serde_json::{Value, json};

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, rule, qualname, target)` of every diagnostic.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String, String)> {
    diags
        .iter()
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                common::tiered_code(d).to_owned(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn d(
    path: &str,
    line: u64,
    rule: &str,
    qualname: &str,
    target: &str,
) -> (String, u64, String, String, String) {
    (
        path.into(),
        line,
        rule.into(),
        qualname.into(),
        target.into(),
    )
}

/// `(path, line, message)` of every related location of the diagnostic of `qualname`.
fn related_of(diags: &[Value], qualname: &str) -> Vec<(String, u64, String)> {
    let diag = diags
        .iter()
        .find(|x| x["qualname"] == qualname)
        .unwrap_or_else(|| panic!("no diagnostic for `{qualname}`: {diags:#?}"));
    diag["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["path"].as_str().unwrap().to_owned(),
                r["line"].as_u64().unwrap(),
                r["message"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn hop(path: &str, line: u64, message: &str) -> (String, u64, String) {
    (path.into(), line, message.into())
}

const API: &str = r#"import functools
import sqlite3
import time

import requests


def _fetch(url):
    return requests.get(url)


class Client:
    def __init__(self, conn: sqlite3.Connection):
        self.conn = conn

    @property
    def text(self):
        return requests.get("https://example.com").text

    @property
    def nested(self):
        return _fetch("https://example.com")

    @functools.cached_property
    def settings(self):
        time.sleep(1)
        return {}

    @property
    def rows(self):
        return self.conn.execute("SELECT 1").fetchall()

    async def refresh(self):
        return self.text


class Base:
    @property
    def data(self):
        return 0

    @property
    def remote(self):
        return requests.get("https://example.com")


class Sub(Base):
    pass


class Slow(Base):
    @property
    def data(self):
        time.sleep(1)
        return 1


class Wrapped(Base):
    @property
    def remote(self):
        return super().remote


class Other:
    nested = None

    def __init__(self):
        self.settings = {}

    def text(self):
        return requests.get("https://example.com")


class Lazy:
    @property
    async def value(self):
        return requests.get("https://example.com")


class Page(requests.Response):
    async def body(self):
        return self.text


class Pool:
    @property
    def client(self):
        import httpx

        return httpx.Client()


class Shape:
    pass


class Square(Shape):
    @property
    def area(self):
        return requests.get("https://example.com")


class Remote:
    @property
    def body(self):
        return requests.get("https://example.com")


from vendor import TracingMixin


class Traced(TracingMixin, Remote):
    pass


class Audited:
    def __getattribute__(self, name):
        return object.__getattribute__(self, name)

    @property
    def remote(self):
        return requests.get("https://example.com")


class Feed:
    @property
    def entries(self):
        return requests.get("https://example.com")


class StaticFeed(Feed):
    entries = []


class Middle(Base):
    remote = "local"


class Child(Middle):
    async def via_super(self):
        return super().remote


class Rebound(Base):
    pass


Rebound.remote = "local"
"#;

const HANDLERS: &str = r#"import requests

from pkg.api import Audited, Base, Client, Feed, Lazy, Other, Pool, Rebound, Shape, Slow, Sub, Traced, Wrapped


async def direct(c: Client):
    return c.text


async def one_deeper(c: Client):
    return c.nested


async def cached(c: Client):
    return c.settings


async def inherited(s: Sub):
    return s.remote


async def overridden(b: Base):
    return b.data


async def through_super(w: Wrapped):
    return w.remote


async def untyped(x):
    return x.text


async def same_names(o: Other):
    return o.text, o.nested, o.settings


async def not_awaited(lazy: Lazy):
    return lazy.value


async def awaited(lazy: Lazy):
    return await lazy.value


async def external(r: requests.Response):
    return r.text


def sync_reader(c: Client):
    return c.text


def report(c: Client, ids):
    for i in ids:
        print(c.rows, i)


def clients(p: Pool, urls):
    for u in urls:
        p.client.get(u)


async def either(x: Sub | Wrapped):
    return x.remote


async def no_getter(s: Shape):
    return s.area


async def traced(t: Traced):
    return t.body


async def audited(a: Audited):
    return a.remote


async def feed_entries(f: Feed):
    return f.entries


async def rebound(r: Rebound):
    return r.remote
"#;

const LOCKS: &str = r#"import threading

from pkg.api import Client

_lock = threading.Lock()


def locked(c: Client):
    with _lock:
        return c.text
"#;

#[test]
fn execution_effects_run_property_getters() {
    let p = Project::new("property_reads_effects");
    p.write("pkg/__init__.py", "")
        .write("pkg/api.py", API)
        .write("pkg/handlers.py", HANDLERS)
        .write("pkg/locks.py", LOCKS);
    let diags = diagnostics(&p, &[]);
    let (a, h) = ("pkg/api.py", "pkg/handlers.py");
    assert_eq!(
        found(&diags),
        vec![
            // `self.text` in an `async def` method: every class the instance may be runs the
            // one getter, which waits on every path.
            d(a, 34, "EFF101", "Client.refresh", "requests.get"),
            // An `async` getter is an `async def`: it reports its own boundary, and reading it
            // (`not_awaited`, `awaited`) reports nothing.
            d(a, 77, "EFF101", "Lazy.value", "requests.get"),
            // `super().remote` in `Child` finds `Middle`'s class attribute after `Child`, not
            // `Base`'s getter.
            d(
                a,
                141,
                "EFF101 [heuristic]",
                "Child.via_super",
                "requests.get"
            ),
            d(h, 7, "EFF101", "direct", "requests.get"),
            // One helper deeper.
            d(h, 11, "EFF101", "one_deeper", "requests.get"),
            // A `functools.cached_property` getter: a read may hand out the value an earlier
            // read computed.
            d(h, 15, "EFF101 [heuristic]", "cached", "time.sleep"),
            // A base-class property read on a subclass instance.
            d(h, 19, "EFF101", "inherited", "requests.get"),
            // An overriding property of a subclass (CHA over `Base`): `Base.data` does not wait.
            d(h, 23, "EFF101 [heuristic]", "overridden", "time.sleep"),
            // An overriding property reading `super().remote`.
            d(h, 27, "EFF101", "through_super", "requests.get"),
            // Property reads in unbounded loops: a query and a fresh client per iteration.
            d(h, 56, "EFF103", "report", "sqlite3.Connection.execute"),
            d(h, 61, "EFF102", "clients", "httpx.Client"),
            // Every member of a union finds a getter that waits.
            d(h, 65, "EFF101", "either", "requests.get"),
            // Not every class the object may be runs a getter: `Shape` finds no definition
            // (only its subclass `Square` defines the property), a base heki does not know
            // comes before the getter (`Traced`), `__getattribute__` runs on every read
            // (`Audited`), and a subclass's class attribute shadows the property (`StaticFeed`).
            d(h, 69, "EFF101 [heuristic]", "no_getter", "requests.get"),
            d(h, 73, "EFF101 [heuristic]", "traced", "requests.get"),
            d(h, 77, "EFF101 [heuristic]", "audited", "requests.get"),
            d(h, 81, "EFF101 [heuristic]", "feed_entries", "requests.get"),
            // A value stored on the class object outside its body (`Rebound.remote = ...`) is
            // what the read finds.
            d(h, 85, "EFF101 [heuristic]", "rebound", "requests.get"),
        ],
        "{diags:#?}"
    );
    // Not reported: an untyped receiver (`untyped`), a method / class attribute / instance
    // attribute sharing a property's name (`same_names`), an un-awaited or awaited `async`
    // getter (`not_awaited`, `awaited`), a property of a class outside the project (`external`,
    // `Page.body`), and a synchronous reader (`sync_reader`).
    let direct = diags.iter().find(|x| x["qualname"] == "direct").unwrap();
    assert_eq!(direct["column"], 12, "at the read itself");
    assert_eq!(
        direct["message"],
        "`pkg.api.Client.text` always runs the waiting call `requests.get` on the event loop (1 call down, on every path)"
    );
    assert_eq!(
        related_of(&diags, "direct"),
        vec![
            hop(h, 7, "`direct` calls `pkg.api.Client.text`"),
            hop(a, 18, "`Client.text` calls `requests.get`"),
        ]
    );
    assert_eq!(
        related_of(&diags, "one_deeper"),
        vec![
            hop(h, 11, "`one_deeper` calls `pkg.api.Client.nested`"),
            hop(a, 22, "`Client.nested` calls `pkg.api._fetch`"),
            hop(a, 9, "`_fetch` calls `requests.get`"),
        ]
    );
    assert_eq!(
        related_of(&diags, "through_super"),
        vec![
            hop(h, 27, "`through_super` calls `pkg.api.Wrapped.remote`"),
            hop(a, 61, "`Wrapped.remote` calls `pkg.api.Base.remote`"),
            hop(a, 44, "`Base.remote` calls `requests.get`"),
        ]
    );
    assert_eq!(
        related_of(&diags, "report"),
        vec![
            hop(h, 56, "`report` calls `pkg.api.Client.rows`"),
            hop(a, 31, "`Client.rows` calls `sqlite3.Connection.execute`"),
        ]
    );
    // `EFF106` (opt-in): a getter doing network I/O read while a lock is held.
    let diags = diagnostics(&p, &["--select", "EFF106"]);
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/locks.py",
            10,
            "EFF106",
            "locked",
            "threading.Lock->requests.get"
        )],
        "{diags:#?}"
    );
    assert_eq!(
        related_of(&diags, "locked"),
        vec![
            hop("pkg/locks.py", 10, "`locked` calls `pkg.api.Client.text`"),
            hop(a, 18, "`Client.text` calls `requests.get`"),
        ]
    );
}

/// A base class whose property `kind` is overridden by `subclasses` properties (the first one
/// blocks), and an `async def` reading `kind` on the base type.
fn overriding_properties(subclasses: usize) -> String {
    let mut src = String::from(
        "import time\n\n\nclass Base:\n    @property\n    def kind(self):\n        return 0\n",
    );
    for i in 0..subclasses {
        let body = if i == 0 {
            "time.sleep(1)".to_owned()
        } else {
            format!("return {i}")
        };
        src.push_str(&format!(
            "\n\nclass Sub{i}(Base):\n    @property\n    def kind(self):\n        {body}\n"
        ));
    }
    src.push_str("\n\nasync def fan_out(b: Base):\n    return b.kind\n");
    src
}

#[test]
fn property_reads_follow_overrides_up_to_the_cha_limit() {
    // `Base.kind` and 8 overriding getters are more candidates than CHA follows
    // (`CHA_CANDIDATE_LIMIT` = 8), so `b.kind` stays unresolved. With 7 overrides it is not.
    let p = Project::new("property_reads_cha");
    p.write("pkg/__init__.py", "")
        .write("pkg/kinds.py", &overriding_properties(8));
    assert_eq!(found(&diagnostics(&p, &[])), vec![]);
    p.write("pkg/kinds.py", &overriding_properties(7));
    assert_eq!(
        found(&diagnostics(&p, &[])),
        vec![d(
            "pkg/kinds.py",
            53,
            "EFF101 [heuristic]",
            "fan_out",
            "time.sleep"
        )]
    );
}

const STATE: &str = r#"from functools import cached_property


class Cart:
    def __init__(self, items):
        self.items = list(items)
        self._owner = "a"

    @property
    def listing(self):
        return list(self.items)

    @cached_property
    def total(self):
        return len(self.listing)

    @property
    def key(self):
        return self._owner

    def __eq__(self, other):
        return self is other

    def __hash__(self):
        return hash(self.key)

    def add(self, item):
        self.items.append(item)

    def transfer(self, owner):
        self._owner = owner


class Tag:
    def __init__(self, name):
        self._name = name

    @property
    def name(self):
        return self._name

    @name.setter
    def name(self, value):
        self._name = value

    def __eq__(self, other):
        return self is other

    def __hash__(self):
        return hash(self.name)

    def rename(self, value):
        self._name = value
"#;

#[test]
fn cached_properties_and_hashes_read_through_properties() {
    let p = Project::new("property_reads_state");
    p.write("pkg/__init__.py", "").write("pkg/state.py", STATE);
    let diags = diagnostics(&p, &["--extend-select", "MUT101,MUT107"]);
    let s = "pkg/state.py";
    assert_eq!(
        found(&diags),
        vec![
            // `total` reads `self.items` through the property `listing`.
            d(s, 28, "MUT101", "Cart.add", "Cart.items->total"),
            // `__hash__` reads `self._owner` through the property `key`.
            d(s, 31, "MUT107", "Cart.transfer", "Cart._owner->__hash__"),
        ],
        "{diags:#?}"
    );
    // Known limitation: `Tag.name` has a setter, so reading it is not followed and
    // `Tag.rename` (writing `self._name`) is not reported.
    assert!(
        !diags.iter().any(|x| x["qualname"] == "Tag.rename"),
        "{diags:#?}"
    );
}

/// A hash reading the property `key`, which the mixin `SharedKey` replaces with a constant
/// earlier along the MRO of `Singleton`: its instances read `"shared"`, not `self.name`.
const SHARED_KEYS: &str = r#"class Keyed:
    def __init__(self, name):
        self.name = name

    @property
    def key(self):
        return self.name.lower()

    def __eq__(self, other):
        return isinstance(other, Keyed) and self.key == other.key

    def __hash__(self):
        return hash(self.key)


class SharedKey:
    key = "shared"


class Singleton(SharedKey, Keyed):
    def rename(self, name):
        self.name = name


class Named(Keyed):
    def rename(self, name):
        self.name = name


class MaybeSharedKey:
    import os
    if os.environ.get("SHARED"):
        key = "shared"
    elif os.environ.get("PRIVATE"):
        key = "private"


class Conditional(MaybeSharedKey, Keyed):
    def rename(self, name):
        self.name = name
"#;

#[test]
fn a_hash_reads_nothing_through_a_property_a_class_attribute_replaces() {
    let p = Project::new("property_reads_shared_keys");
    p.write("pkg/__init__.py", "")
        .write("pkg/keys.py", SHARED_KEYS);
    let diags = diagnostics(&p, &["--extend-select", "MUT107"]);
    let s = "pkg/keys.py";
    assert_eq!(
        found(&diags),
        vec![
            d(s, 27, "MUT107", "Named.rename", "Keyed.name->__hash__"),
            // Both bindings can be skipped, so the hash can still read the property.
            d(
                s,
                40,
                "MUT107",
                "Conditional.rename",
                "Keyed.name->__hash__"
            ),
        ],
        "{diags:#?}"
    );
}

const CONTRACTS: &str = r#"[project]
name = "t"

[[tool.heki.write-owners]]
name = "store"
targets = ["Model.fields"]
allowed-writers = ["*Store*"]

[[tool.heki.read-owners]]
name = "kids"
targets = ["Model.children"]
allowed-readers = ["*Store*"]

[[tool.heki.effect-boundaries]]
name = "pure"
scopes = ["*.render", "*.render_*"]
forbid = ["blocking"]
forbid-writes = ["Model.fields"]
"#;

const MODEL: &str = r#"import requests


class Model:
    def __init__(self):
        self.fields = []
        self.children = []
        self._fields = []

    @property
    def payload(self):
        return requests.get("https://example.com").json()

    @property
    def resolved(self):
        if not self.fields:
            self.fields = list(self._fields)
        return self.fields

    @property
    def _kids(self):
        return self.children

    @property
    def _view(self):
        return self._fields

    @_view.setter
    def _view(self, value):
        self.fields = value + self.children

    def render(self):
        return self.payload, self.resolved

    def render_view(self):
        return self._view


def summary(m: Model):
    return m._kids


def view_of(m: Model):
    return m._view
"#;

#[test]
fn contracts_follow_getters_but_not_setters() {
    let p = Project::new("property_reads_contracts");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/model.py", MODEL);
    let diags = diagnostics(&p, &[]);
    let m = "pkg/model.py";
    assert_eq!(
        found(&diags),
        vec![
            // A public getter's own write is reported where it is.
            d(m, 17, "MUT201", "Model.resolved", "Model.fields"),
            // The setter of `_view` writes and reads guarded fields; reading `_view` runs only
            // the getter, so the reports stay in the setter (no `MUT201` / `MUT203` / `EFF201`
            // at `render_view` or `view_of`).
            d(m, 30, "MUT201", "Model._view", "Model.fields"),
            d(m, 30, "MUT203", "Model._view", "Model.children"),
            // A scope function reading properties whose getters block and write.
            d(m, 33, "EFF201", "Model.render", "pure:blocking_net"),
            d(m, 33, "EFF201", "Model.render", "pure:Model.fields"),
            // A private getter with project readers hands its read to them.
            d(m, 40, "MUT203", "summary", "Model.children"),
        ],
        "{diags:#?}"
    );
    let eff201: Vec<&str> = diags
        .iter()
        .filter(|x| x["rule_code"] == "EFF201")
        .map(|x| x["message"].as_str().unwrap())
        .collect();
    assert_eq!(
        eff201,
        vec![
            "`Model.render` reaches blocking-net (`requests.get` via `pkg.model.Model.payload`), which effect boundary `pure` forbids",
            "`Model.render` writes `Model.fields` (by attribute via `pkg.model.Model.resolved`), which effect boundary `pure` forbids",
        ]
    );
    let summary = diags.iter().find(|x| x["qualname"] == "summary").unwrap();
    assert_eq!(
        summary["message"],
        "`summary` reads `Model.children` (by attribute) via `pkg.model.Model._kids` outside the read owners of `kids`"
    );
    assert_eq!(
        related_of(&diags, "summary"),
        vec![hop(m, 40, "`summary` calls `pkg.model.Model._kids`")]
    );
}

const LSP_API: &str = "class Client:\n    @property\n    def remote(self):\n        return 1\n";
const LSP_API_BLOCKING: &str = "import requests\n\n\nclass Client:\n    @property\n    def remote(self):\n        return requests.get(\"https://example.com\")\n";
const LSP_HANDLER: &str =
    "from pkg.api import Client\n\n\nasync def handler(c: Client):\n    return c.remote\n";

/// Edit, write, and save `rel` (the way an editor saves a changed document).
fn save(lsp: &mut Lsp, p: &Project, rel: &str, version: i32, text: &str) {
    let u = uri(&p.dir.join(rel));
    lsp.change(&u, version, text);
    p.write(rel, text);
    lsp.notify(
        "textDocument/didSave",
        json!({"textDocument": {"uri": u}, "text": text}),
    );
}

#[test]
fn lsp_reader_follows_a_getter_edit_in_another_file() {
    let p = Project::new("property_reads_lsp");
    p.write("pkg/__init__.py", "")
        .write("pkg/api.py", LSP_API)
        .write("pkg/handler.py", LSP_HANDLER);
    let (api, handler) = (
        uri(&p.dir.join("pkg/api.py")),
        uri(&p.dir.join("pkg/handler.py")),
    );
    let mut lsp = Lsp::start(&p.dir, &["server", "--stdio"]);
    lsp.request(
        "initialize",
        json!({"processId": null, "rootUri": uri(&p.dir), "capabilities": {}}),
    );
    lsp.notify("initialized", json!({}));
    lsp.ready();
    lsp.open(&handler, LSP_HANDLER);
    lsp.diagnostics(&handler, <[Value]>::is_empty);
    lsp.open(&api, LSP_API);
    lsp.diagnostics(&api, <[Value]>::is_empty);

    // The getter starts blocking: saving it re-checks the reader's file.
    save(&mut lsp, &p, "pkg/api.py", 2, LSP_API_BLOCKING);
    let diags = lsp.diagnostics(&handler, |d| !d.is_empty());
    assert_eq!(codes(&diags), vec!["EFF101"]);
    assert_eq!(
        diags[0]["range"]["start"],
        json!({"line": 4, "character": 11})
    );
    let related = diags[0]["relatedInformation"].as_array().unwrap();
    assert_eq!(related[0]["location"]["uri"], handler);
    assert_eq!(related[1]["location"]["uri"], api);
    assert_eq!(
        related[1]["location"]["range"]["start"],
        json!({"line": 6, "character": 15})
    );

    // The getter stops blocking: the reader's diagnostic goes away.
    save(&mut lsp, &p, "pkg/api.py", 3, LSP_API);
    lsp.diagnostics(&handler, <[Value]>::is_empty);
    lsp.stop(true);
}

const ACCOUNT: &str = r#"class Account:
    def __init__(self) -> None:
        self._balance = 0
        self._data: dict[str, int] = {}
        self._log: list[int] = []
        self.balance = 1

    @property
    def balance(self) -> int:
        return self._balance

    @balance.setter
    def balance(self, value: int) -> None:
        self._balance = value

    @balance.deleter
    def balance(self) -> None:
        self._log.append(self._balance)
        del self._balance

    @property
    def limit(self) -> int:
        return self._data["limit"]

    @limit.setter
    def limit(self, value: int) -> None:
        self._data["limit"] = value

    @limit.deleter
    def limit(self) -> None:
        del self._data["limit"]

    @property
    def total(self) -> int:
        return self._balance

    @total.setter
    def total(self, value: int) -> None:
        self._store(value)

    @total.deleter
    def total(self) -> None:
        other = Account()
        other._balance = 0
        seen: dict[str, int] = {}
        seen["limit"] = 0

    def _store(self, value: int) -> None:
        self._balance = value

    def deposit(self, n: int) -> None:
        self.balance += n
"#;

const ACCOUNT_USE: &str = r#"from shop.account import Account


class Savings(Account):
    pass


def assigns(a: Account) -> None:
    a.balance = 5


def adds(a: Account) -> None:
    a.balance += 5


def deletes(a: Account) -> None:
    del a.balance


def by_setattr(a: Account) -> None:
    setattr(a, "balance", 5)


def on_a_subclass(a: Savings) -> None:
    a.balance = 5


def _helper(a: Account) -> None:
    a.balance = 5


def through_a_helper(a: Account) -> None:
    _helper(a)


def an_item(a: Account) -> None:
    a.limit = 5


def deletes_an_item(a: Account) -> None:
    del a.limit


def in_the_instance_dict(a: Account) -> None:
    a.__dict__["balance"] = 5


def through_a_method(a: Account) -> None:
    a.total = 5


def deletes_the_total(a: Account) -> None:
    del a.total


def deposits(a: Account) -> None:
    a.deposit(5)
"#;

/// `qualname message` of each report of the project of `ACCOUNT` and `ACCOUNT_USE` under
/// `config`.
fn account_reports(name: &str, config: &str) -> Vec<String> {
    let p = Project::new(name);
    p.write("heki.toml", config)
        .write("shop/__init__.py", "")
        .write("shop/account.py", ACCOUNT)
        .write("shop/use.py", ACCOUNT_USE);
    (diagnostics(&p, &[]).iter())
        .map(|d| format!("{} {}", d["line"], d["message"].as_str().unwrap()))
        .collect()
}

/// Assigning a property runs its setter, so where the contract allows the setter, the code that
/// assigns answers for what the setter stores; deleting it runs the deleter.
#[test]
fn an_assignment_through_a_setter_writes_what_the_setter_stores() {
    let balance = |keys: &str| {
        format!("[[write-owners]]\nname = \"balance\"\ntargets = [\"Account._balance\"]\n{keys}\n")
    };
    let outside = |line: u32, function: &str, how: &str| {
        format!(
            "{line} `{function}` writes `Account._balance` ({how} of `Account.balance`) outside the write owners of `balance`"
        )
    };
    let everywhere = [
        outside(9, "assigns", "by attribute, through the setter"),
        outside(13, "adds", "by attribute, through the setter"),
        outside(
            17,
            "deletes",
            "by deleting the attribute, through the deleter",
        ),
        outside(21, "by_setattr", "with `setattr`, through the setter"),
        outside(25, "on_a_subclass", "by attribute, through the setter"),
        outside(33, "through_a_helper", "by attribute, through the setter")
            .replace(") outside", ") via `shop.use._helper` outside"),
    ];
    assert_eq!(
        account_reports(
            "setter_stores_class",
            &balance("allowed-writers = [\"Account.*\"]")
        ),
        everywhere
    );
    // The class's own methods are its writers here as well, on their own receiver.
    assert_eq!(
        account_reports(
            "setter_stores_receiver",
            &balance("own-receiver = \"allow\"")
        ),
        everywhere
    );
    // The setter alone is allowed: a method of the class assigning the property is not.
    let setter =
        balance("allowed-writers = [\"Account.balance\", \"Account._store\", \"Account.total\"]");
    let deposit = outside(52, "Account.deposit", "by attribute, through the setter")
        + ": called from `shop.use.deposits` (line 57), which is not an owner";
    let with_deposit: Vec<String> = [deposit].into_iter().chain(everywhere.clone()).collect();
    assert_eq!(
        account_reports("setter_stores_setter", &setter),
        with_deposit
    );
    // A setter and a deleter that are no allowed writers answer for their stores themselves.
    let messages = account_reports(
        "setter_stores_judged",
        &balance("allowed-writers = [\"Account.deposit\", \"Account._store\", \"Account.total\"]"),
    );
    assert_eq!(
        messages,
        [
            "14 `Account.balance` writes `Account._balance` (by attribute) outside the write owners of `balance`",
            "19 `Account.balance` writes `Account._balance` (by deleting the attribute) outside the write owners of `balance`",
        ]
    );
    // Forbidden writers: the setter is none of them, the code assigning is.
    let forbidden = account_reports(
        "setter_stores_forbidden",
        &balance("forbidden-writers = [\"shop.use.assigns\"]"),
    );
    assert_eq!(
        forbidden,
        [
            "9 `assigns` writes `Account._balance` (by attribute, through the setter of `Account.balance`) inside the forbidden writers of `balance`"
        ]
    );
    // A target naming the property judges the assignments by its name, once.
    let property = "[[write-owners]]\nname = \"balance\"\ntargets = [\"Account.balance\", \"Account._balance\"]\nallowed-writers = [\"Account.*\"]\n";
    let found = account_reports("setter_stores_property", property);
    assert_eq!(found.len(), everywhere.len() + 1, "{found:#?}");
    assert!(
        (found.iter())
            .all(|m| m.contains("writes `Account.balance` (") && !m.contains("through the")),
        "{found:#?}"
    );
}

/// Whether the lock of the contract is held is a question about the setter's body, not about
/// the code that assigns.
#[test]
fn a_lock_is_asked_of_the_setter_and_not_of_the_assignment() {
    let p = Project::new("setter_stores_guarded");
    p.write(
        "heki.toml",
        "[[write-owners]]\nname = \"size\"\ntargets = [\"Cache._size\"]\nallowed-writers = [\"Cache.*\"]\nguarded-by = \"Cache._lock\"\n",
    )
    .write(
        "cache.py",
        "import threading\n\n\nclass Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n        self._size = 0\n\n    @property\n    def size(self) -> int:\n        return self._size\n\n    @size.setter\n    def size(self, value: int) -> None:\n        self._size = value\n\n\ndef resize(cache: Cache) -> None:\n    cache.size = 5\n",
    );
    let messages: Vec<String> = (diagnostics(&p, &[]).iter())
        .map(|d| d["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(messages, Vec::<String>::new());
}

/// A setter that changes one entry of a container writes that entry.
#[test]
fn a_setter_storing_an_entry_writes_the_entry() {
    let entry = |key: &str| {
        format!(
            "[[write-owners]]\nname = \"data\"\ntargets = [\"Account._data[\\\"{key}\\\"]\"]\nallowed-writers = [\"Account.*\"]\n"
        )
    };
    assert_eq!(
        account_reports("setter_stores_entry", &entry("limit")),
        [
            "37 `an_item` writes `Account._data[\"limit\"]` (by attribute, through the setter of `Account.limit`) outside the write owners of `data`",
            "41 `deletes_an_item` writes `Account._data[\"limit\"]` (by deleting the attribute, through the deleter of `Account.limit`) outside the write owners of `data`",
        ]
    );
    assert_eq!(
        account_reports("setter_stores_other_entry", &entry("other")),
        Vec::<String>::new()
    );
}

/// `forbid-writes` of a boundary takes the assignment as the write of what the setter stores,
/// unless the setter is a scope, which reports its own store, or `allow-calls` names it.
#[test]
fn a_boundary_forbids_an_assignment_through_a_setter() {
    let boundary = |scopes: &str, keys: &str| {
        format!(
            "[[effect-boundaries]]\nname = \"use\"\nscopes = [{scopes}]\nforbid-writes = [\"Account._balance\"]\n{keys}"
        )
    };
    let lines = |name: &str, config: &str| -> Vec<String> {
        (account_reports(name, config).iter())
            .map(|m| m.split(' ').take(2).collect::<Vec<_>>().join(" "))
            .collect()
    };
    let all = account_reports("setter_boundary", &boundary("\"shop.use.*\"", ""));
    assert_eq!(
        all.iter()
            .map(|m| m.split(' ').nth(1).unwrap())
            .collect::<Vec<_>>(),
        [
            "`assigns`",
            "`adds`",
            "`deletes`",
            "`by_setattr`",
            "`on_a_subclass`",
            "`_helper`",
            "`deposits`",
        ],
        "{all:#?}"
    );
    assert_eq!(
        lines(
            "setter_boundary_allowed",
            &boundary(
                "\"shop.use.assigns\"",
                "allow-calls = [\"Account.balance\"]\n"
            )
        ),
        Vec::<String>::new()
    );
    assert_eq!(
        lines(
            "setter_boundary_scope",
            &boundary("\"shop.use.assigns\", \"Account.balance\"", "")
        ),
        ["14 `Account.balance`"]
    );
}

/// `line rule function: message` of each report on `use.py`, and of each on `shop.py` with the
/// file before it, of a project of the two modules under `config`.
fn setter_reports(name: &str, config: &str, shop: &str, use_: &str) -> Vec<String> {
    let p = Project::new(name);
    let classes = if shop.contains("class Savings") {
        "Account, Savings"
    } else {
        "Account"
    };
    p.write("heki.toml", config).write("shop.py", shop).write(
        "use.py",
        &format!("import copy\n\nfrom shop import {classes}\n\n\n{use_}"),
    );
    (diagnostics(&p, &["--select", "MUT201,EFF201"]).iter())
        .map(|d| {
            let file = if d["path"] == "shop.py" {
                "shop.py "
            } else {
                ""
            };
            let (line, rule) = (&d["line"], d["rule_code"].as_str().unwrap());
            format!("{file}{line} {rule} {}", d["qualname"].as_str().unwrap())
        })
        .collect()
}

/// A `write-owners` contract on `target` that allows the methods of `Account`, and a boundary of
/// the functions of `use.py` that forbids writing it.
fn owned_and_forbidden(target: &str) -> String {
    let target = target.replace('"', "\\\"");
    format!(
        "[[write-owners]]\nname = \"owned\"\ntargets = [\"{target}\"]\nallowed-writers = [\"Account.*\"]\n\n[[effect-boundaries]]\nname = \"use\"\nscopes = [\"use.*\"]\nforbid-writes = [\"{target}\"]\n"
    )
}

/// `class Account` with a property `balance` that `accessors` completes.
fn account(accessors: &str) -> String {
    format!(
        "KEY = \"limit\"\n\n\nclass Account:\n    def __init__(self) -> None:\n        self._balance = 0\n        self._data: dict[str, int] = {{}}\n        self._log: list[int] = []\n\n    @property\n    def balance(self) -> int:\n        return 0\n\n{accessors}"
    )
}

const ASSIGNS: &str = "def assigns(a: Account) -> None:\n    a.balance = 5\n";
const DELETES: &str = "def deletes(a: Account) -> None:\n    del a.balance\n";

/// Both contracts report the assignment and nothing else.
fn both(line: u32, function: &str) -> [String; 2] {
    ["EFF201", "MUT201"].map(|rule| format!("{line} {rule} {function}"))
}

/// The accessors of a class come from what the decorators of its body install: a getter needs no
/// return type, and a decorator may name the property of a base class.
#[test]
fn the_accessors_of_a_class_are_what_its_body_installs() {
    let setter = "    @balance.setter\n    def balance(self, value: int) -> None:\n        self._balance = value\n";
    let untyped = account(setter).replace("def balance(self) -> int", "def balance(self)");
    let config = owned_and_forbidden("Account._balance");
    assert_eq!(
        setter_reports("setter_untyped_getter", &config, &untyped, ASSIGNS),
        both(7, "assigns")
    );
    // A subclass that assigns the property on its instances leaves the setter in place.
    let stored = format!(
        "{}\n\nclass Savings(Account):\n    def __init__(self) -> None:\n        super().__init__()\n        self.balance = 0\n",
        account(setter)
    );
    let on_savings = ASSIGNS.replace("Account", "Savings");
    assert_eq!(
        setter_reports("setter_stored_on_instance", &config, &stored, &on_savings),
        both(7, "assigns")
    );
    // A subclass's own setter replaces the base's, and keeps the deleter.
    let overriding = format!(
        "{}\n    @balance.deleter\n    def balance(self) -> None:\n        self._log = []\n\n\nclass Savings(Account):\n    @Account.balance.setter\n    def balance(self, value: int) -> None:\n        self._data = {{}}\n",
        account(setter)
    );
    let both_ways = format!("{on_savings}\n\n{}", DELETES.replace("Account", "Savings"));
    let of = |target: &str| {
        let config = owned_and_forbidden(target).replace("Account.*", "*.balance");
        setter_reports("setter_overridden", &config, &overriding, &both_ways)
    };
    assert_eq!(of("Account._balance"), Vec::<String>::new());
    assert_eq!(of("Account._data"), both(7, "assigns"));
    assert_eq!(of("Account._log"), both(11, "deletes"));
    // A subclass's own getter keeps the setter of the base.
    let read_anew = overriding
        .replace(
            "self, value: int) -> None:\n        self._data = {}",
            "self) -> int:\n        return 1",
        )
        .replace("@Account.balance.setter", "@Account.balance.getter");
    let found = setter_reports("setter_kept", &config, &read_anew, &on_savings);
    assert_eq!(found, both(7, "assigns"));
    // A property without a setter hides the base's: the assignment raises.
    let hidden = overriding.replace("    @Account.balance.setter\n", "    @property\n");
    let found = setter_reports("setter_hidden", &config, &hidden, &both_ways);
    assert_eq!(found, Vec::<String>::new());
    // A class whose module binds the name again has no such setter.
    let rebound = format!("{}\n\nAccount.balance = 0\n", account(setter));
    let found = setter_reports("setter_rebound", &config, &rebound, ASSIGNS);
    assert_eq!(found, Vec::<String>::new());
}

/// What the body of a setter writes is what its summary holds: also through `setattr` and the
/// namespace of the object, but no call of a project method that shares the name of a change in
/// place, and nothing where an assignment does not run the body.
#[test]
fn a_setter_writes_what_its_body_writes() {
    let reports = |name: &str, target: &str, body: &str| {
        let shop = account(&format!(
            "    @balance.setter\n    def balance(self, value: int) -> None:\n        {body}\n"
        ));
        setter_reports(name, &owned_and_forbidden(target), &shop, ASSIGNS)
    };
    for (i, body) in [
        "setattr(self, \"_balance\", value)",
        "object.__setattr__(self, \"_balance\", value)",
        "self.__dict__[\"_balance\"] = value",
        "del self._balance",
        "delattr(self, \"_balance\")",
    ]
    .into_iter()
    .enumerate()
    {
        let found = reports(&format!("setter_body_{i}"), "Account._balance", body);
        assert_eq!(found, both(7, "assigns"), "{body}");
    }
    for (i, body) in [
        "yield value\n        self._balance = value",
        "other = Account()\n        other._balance = value",
    ]
    .into_iter()
    .enumerate()
    {
        let found = reports(&format!("setter_no_body_{i}"), "Account._balance", body);
        assert_eq!(found, Vec::<String>::new(), "{body}");
    }
    let coroutine = account(
        "    @balance.setter\n    async def balance(self, value: int) -> None:\n        self._balance = value\n",
    );
    let config = owned_and_forbidden("Account._balance");
    let found = setter_reports("setter_coroutine", &config, &coroutine, ASSIGNS);
    assert_eq!(found, Vec::<String>::new());
    // `Tally.add` changes nothing.
    let tally = "class Tally:\n    def add(self, a: int, b: int) -> int:\n        return a + b\n\n\nclass Account:\n    def __init__(self) -> None:\n        self._tally = Tally()\n        self._balance = 0\n\n    @property\n    def balance(self) -> int:\n        return self._balance\n\n    @balance.setter\n    def balance(self, value: int) -> None:\n        self._balance = self._tally.add(value, 10)\n";
    let config = owned_and_forbidden("Account._tally");
    let found = setter_reports("setter_project_method", &config, tally, ASSIGNS);
    assert_eq!(found, Vec::<String>::new());
}

/// An entry an accessor changes keeps its key: a constant one hits the target naming it, and one
/// the setter computes may be any entry, which a boundary reports as a key it cannot tell.
#[test]
fn an_accessor_changes_the_entry_its_body_names() {
    let limit = "Account._data[\"limit\"]";
    let changed = |name: &str, target: &str, body: &str| {
        let shop = account(&format!(
            "    @balance.setter\n    def balance(self, value: int) -> None:\n        self._data[KEY] = value\n\n    @balance.deleter\n    def balance(self) -> None:\n        {body}\n"
        ))
        .replace("KEY = \"limit\"", "from typing import Final\n\nKEY: Final = \"limit\"");
        let both_ways = format!("{ASSIGNS}\n\n{DELETES}");
        setter_reports(name, &owned_and_forbidden(target), &shop, &both_ways)
    };
    let every = [both(7, "assigns"), both(11, "deletes")].concat();
    let pop = "self._data.pop(\"limit\")";
    assert_eq!(changed("setter_key", limit, pop), every);
    let other = "Account._data[\"other\"]";
    let none = Vec::<String>::new();
    assert_eq!(changed("setter_other_key", other, pop), none);
    let computed = "self._data[str(len(self._log))] = 0";
    assert_eq!(
        changed("setter_computed_key", other, computed),
        ["11 EFF201 deletes"]
    );
    let passed = account(
        "    @balance.setter\n    def balance(self, value: str) -> None:\n        self._data[value] = 0\n",
    );
    assert_eq!(
        setter_reports(
            "setter_passed_key",
            &owned_and_forbidden(limit),
            &passed,
            ASSIGNS
        ),
        ["7 EFF201 assigns"]
    );
}

/// A setter that changes a container in place changes the one the object shares: the assignment
/// constructs a copy's attribute, not the list the copy holds with its original. An object made
/// by its class owns its containers.
#[test]
fn a_change_in_place_through_a_setter_reaches_what_a_copy_shares() {
    let setter = |body: &str| {
        account(&format!(
            "    @balance.setter\n    def balance(self, value: int) -> None:\n        {body}\n"
        ))
    };
    let use_ = "def on_a_copy(a: Account) -> None:\n    b = copy.copy(a)\n    b.balance = 5\n\n\ndef on_a_new_one() -> None:\n    b = Account()\n    b.balance = 5\n\n\ndef _fill(b: Account) -> None:\n    b.balance = 5\n\n\ndef fills_a_copy(a: Account) -> None:\n    _fill(copy.copy(a))\n\n\ndef fills_a_new_one() -> None:\n    _fill(Account())\n\n\ndef _made(a: Account) -> Account:\n    return copy.copy(a)\n\n\ndef on_a_made_copy(a: Account) -> None:\n    b = _made(a)\n    b.balance = 5\n";
    let config = |target: &str| {
        owned_and_forbidden(target).replace(
            "scopes = [\"use.*\"]",
            "scopes = [\"use.on_a_copy\", \"use.on_a_new_one\", \"use.fills_a_copy\", \"use.fills_a_new_one\", \"use.on_a_made_copy\"]",
        )
    };
    let in_place = setter("self._log.append(value)");
    let found = setter_reports("setter_in_place", &config("Account._log"), &in_place, use_);
    let shared = |rule: &str, helper: u32| {
        [
            format!("8 {rule} on_a_copy"),
            format!("{helper} {rule} fills_a_copy"),
            format!("34 {rule} on_a_made_copy"),
        ]
    };
    let mut expected = [shared("EFF201", 21), shared("MUT201", 21)].concat();
    expected.sort_by_key(|r| r.split(' ').next().unwrap().parse::<u32>().unwrap());
    assert_eq!(found, expected);
    let directly = use_.replace("b.balance = 5", "b._log.append(5)");
    let found = setter_reports(
        "setter_directly",
        &config("Account._log"),
        &in_place,
        &directly,
    );
    assert_eq!(found, expected);
    // A report on the property itself takes the place of the change, but not where the property
    // is constructed.
    let (made_here, _) = use_.split_once("def _fill").unwrap();
    let on_any = format!("{made_here}{ASSIGNS}");
    for (i, targets) in ["Account.balance\", \"Account._log", "Account.*"]
        .iter()
        .enumerate()
    {
        let named = owned_and_forbidden(targets).replace("\\\"", "\"");
        let found = setter_reports(&format!("setter_named_{i}"), &named, &in_place, &on_any);
        let expected = [both(8, "on_a_copy"), both(17, "assigns")].concat();
        assert_eq!(found, expected, "{targets}");
    }
    let rebinds = setter("self._log = [value]");
    let found = setter_reports("setter_rebinds", &config("Account._log"), &rebinds, use_);
    assert_eq!(found, Vec::<String>::new());
}

/// An assignment is left to the report in the setter's body only where the same contract judges
/// that body for the same target: the body of an inherited setter writes the base class.
#[test]
fn an_inherited_setter_answers_for_its_own_class() {
    let shop = format!(
        "{}\n\nclass Savings(Account):\n    pass\n",
        account(
            "    @balance.setter\n    def balance(self, value: int) -> None:\n        self._balance = value\n"
        )
    );
    let on_savings = ASSIGNS.replace("Account", "Savings");
    let config = |targets: &str| {
        format!(
            "[[write-owners]]\nname = \"owned\"\ntargets = [{targets}]\nallowed-writers = [\"*.__init__\"]\n\n[[effect-boundaries]]\nname = \"use\"\nscopes = [\"use.*\", \"Account.balance\"]\nforbid-writes = [{targets}]\n"
        )
    };
    let savings = config("\"Savings._balance\"");
    assert_eq!(
        setter_reports("setter_inherited", &savings, &shop, &on_savings),
        both(7, "assigns")
    );
    let account = config("\"Account._balance\"");
    assert_eq!(
        setter_reports("setter_inherited_body", &account, &shop, &on_savings),
        both(16, "Account.balance").map(|r| format!("shop.py {r}"))
    );
}

/// `line rule function target` of each report on what a setter or its caller stores under
/// `config`: the attribute the message names first.
fn stored_attributes(name: &str, config: &str, shop: &str, use_: &str) -> Vec<String> {
    let p = Project::new(name);
    p.write("heki.toml", config)
        .write("shop.py", shop)
        .write("use.py", use_);
    (diagnostics(&p, &["--select", "MUT201,EFF201"]).iter())
        .map(|d| {
            let message = d["message"].as_str().unwrap();
            let named = message.split('`').find(|t| t.contains("._")).unwrap();
            let (rule, function) = (&d["rule_code"], &d["qualname"]);
            let words = [&d["line"], rule, function].map(|v| v.to_string().replace('"', ""));
            format!("{} {named}", words.join(" "))
        })
        .collect()
}

/// A setter in the scopes answers for the entries its own body is judged by, and the assignment
/// for the others, whichever entry comes first.
#[test]
fn an_assignment_answers_for_the_entries_the_setter_does_not() {
    let reports = |name: &str, entries: &str, body: &str| {
        let shop = format!(
            "{}\n\nclass Savings(Account):\n    pass\n",
            account(&format!(
                "    @balance.setter\n    def balance(self, value: int) -> None:\n        {body}\n"
            ))
        );
        let config = format!(
            "[[effect-boundaries]]\nname = \"use\"\nscopes = [\"use.*\", \"Account.balance\"]\nforbid-writes = [{entries}]\n"
        );
        let use_ = format!(
            "from shop import Savings\n\n\n{}",
            ASSIGNS.replace("Account", "Savings")
        );
        stored_attributes(name, &config, &shop, &use_)
    };
    for (attr, body) in [
        ("_balance", "self._balance = value"),
        ("_data", "self._data[str(value)] = 0"),
    ] {
        let entry = |class: &str| match attr {
            "_data" => format!("'{class}._data[\"limit\"]'"),
            _ => format!("'{class}.{attr}'"),
        };
        let (base, own) = (entry("Account"), entry("Savings"));
        for entries in [format!("{base}, {own}"), format!("{own}, {base}")] {
            let expected = [
                format!("16 EFF201 Account.balance Account.{attr}"),
                format!("5 EFF201 assigns Savings.{attr}"),
            ];
            let found = reports(&format!("setter_left{attr}"), &entries, body);
            assert_eq!(found, expected, "{entries}");
        }
    }
}

/// A base of the library that defines no property leaves the lookup to the bases after it; a
/// base heki does not know may define the name.
#[test]
fn a_setter_is_found_past_a_known_base_of_the_library() {
    let on_savings = ASSIGNS.replace("Account", "Savings");
    let config = owned_and_forbidden("Account._balance");
    let reports = |name: &str, imports: &str, bases: &str| {
        let shop = format!(
            "{imports}\n\n{}\n\nclass Savings({bases}):\n    pass\n",
            account(
                "    @balance.setter\n    def balance(self, value: int) -> None:\n        self._balance = value\n"
            )
        );
        setter_reports(name, &config, &shop, &on_savings)
    };
    let abc = "from abc import ABC";
    assert_eq!(
        reports("setter_past_abc", abc, "ABC, Account"),
        both(7, "assigns")
    );
    let generic = "from typing import Generic, TypeVar\n\nT = TypeVar(\"T\")";
    assert_eq!(
        reports("setter_past_generic", generic, "Generic[T], Account"),
        both(7, "assigns")
    );
    let unknown = "from elsewhere import Base";
    assert_eq!(
        reports("setter_past_unknown", unknown, "Base, Account"),
        Vec::<String>::new()
    );
}
