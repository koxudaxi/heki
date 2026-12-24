//! `guarded-by` on `write-owners` end to end: a write of a target holding the lock the contract
//! names is allowed, one holding none of it is reported (`MUT201`). Reported: a write holding no
//! lock, holding another lock, a private helper's write called without the lock, a write through
//! an alias of the container, a module global. Allowed: a write holding the lock, under nested
//! locks, under a condition made on the lock, after a helper returning holding it, in a private
//! helper every caller of which holds it, by an `allowed-writers` function, in the constructor.
//! Reported too: private helpers no call of which heki sees, and a write in a generator a helper
//! iterates, through the call of the helper, holding no lock there. Allowed: the same holding the
//! lock there, a generator a plain function returns iterated holding it, and of two generators
//! one helper call iterates the one made on `self` (the one made on another object is reported). `EFF117` leaves the
//! state to the contract, a class attribute written through its class too, and keeps the writes a
//! target of one entry leaves out. A write through a typed parameter holding a module lock, and a
//! contract naming a condition held through the lock it is made on. A lock naming nothing and
//! malformed ones.

mod common;

use common::Project;
use serde_json::Value;

const CACHE: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._other = threading.Lock()
        self._cond = threading.Condition(self._lock)
        self._entries: dict[str, int] = {}
        self._hits = 0

    def put(self, key: str, value: int) -> None:
        with self._lock:
            self._entries[key] = value

    def nested(self, key: str) -> None:
        with self._other:
            with self._lock:
                self._entries.pop(key, None)

    def wait_put(self, key: str) -> None:
        with self._cond:
            self._entries[key] = 0

    def _acquire(self) -> None:
        self._lock.acquire()

    def taken(self) -> None:
        self._acquire()
        try:
            self._hits = 0
        finally:
            self._lock.release()

    def _bump(self) -> None:
        self._hits += 1

    def hit(self) -> None:
        with self._lock:
            self._bump()

    def close(self) -> None:
        self._entries.clear()

    def reset(self) -> None:
        self._entries = {}

    def under_other(self) -> None:
        with self._other:
            self._hits = 0

    def _drop(self, key: str) -> None:
        del self._entries[key]

    def drop(self, key: str) -> None:
        self._drop(key)

    def start(self) -> None:
        threading.Thread(target=self.reset, daemon=True).start()

    def alias(self, key: str) -> None:
        entries = self._entries
        entries[key] = 1
"#;

const STATE: &str = r#"import threading

_LOCK = threading.Lock()
_REGISTRY: dict[str, int] = {}


def register(name: str) -> None:
    global _REGISTRY
    with _LOCK:
        _REGISTRY = {**_REGISTRY, name: 1}


def clear() -> None:
    global _REGISTRY
    _REGISTRY = {}
"#;

const CONTRACTS: &str = r#"[project]
name = "pkg"

[[tool.heki.write-owners]]
name = "cache"
targets = ["pkg.cache.Cache._entries", "pkg.cache.Cache._hits"]
guarded-by = "pkg.cache.Cache._lock"
allowed-writers = ["Cache.close"]

[[tool.heki.write-owners]]
name = "registry"
targets = ["pkg.state._REGISTRY"]
guarded-by = "pkg.state._LOCK"
"#;

fn project(name: &str, pyproject: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject)
        .write("pkg/__init__.py", "")
        .write("pkg/cache.py", CACHE)
        .write("pkg/state.py", STATE);
    p
}

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(rule, path, line, qualname)` of every diagnostic, sorted.
fn found(diags: &[Value]) -> Vec<(String, String, u64, String)> {
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["rule_code"].as_str().unwrap().to_owned(),
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn d(rule: &str, path: &str, line: u64, qualname: &str) -> (String, String, u64, String) {
    (rule.into(), path.into(), line, qualname.into())
}

#[test]
fn a_write_holding_no_lock_of_the_contract_is_reported() {
    let p = project("guarded_by_writes", CONTRACTS);
    let diags = diagnostics(&p, &["--select", "MUT201,EFF117"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT201", "pkg/cache.py", 46, "Cache.reset"),
            d("MUT201", "pkg/cache.py", 50, "Cache.under_other"),
            d("MUT201", "pkg/cache.py", 56, "Cache.drop"),
            d("MUT201", "pkg/cache.py", 63, "Cache.alias"),
            d("MUT201", "pkg/state.py", 15, "clear"),
        ],
        "{diags:#?}"
    );
    let reset = &diags[0];
    assert_eq!(
        reset["message"],
        "`Cache.reset` writes `pkg.cache.Cache._entries` (by attribute) holding no \
         `pkg.cache.Cache._lock`, the lock of `cache`",
        "{reset:#?}"
    );
    let help = reset["help"].as_str().unwrap();
    assert!(
        help.starts_with("hold `pkg.cache.Cache._lock`"),
        "{reset:#?}"
    );
    let clear = &diags[4];
    assert_eq!(
        clear["message"],
        "`clear` writes `pkg.state._REGISTRY` (under `global`) holding no `pkg.state._LOCK`, \
         the lock of `registry`",
        "{clear:#?}"
    );
}

#[test]
fn eff117_leaves_the_state_of_a_lock_contract_to_it() {
    let plain = CONTRACTS.replace("guarded-by = \"pkg.cache.Cache._lock\"\n", "");
    let p = project("guarded_by_eff117", &plain);
    let diags = diagnostics(&p, &["--select", "EFF117", "--ignore", "MUT201"]);
    assert_eq!(
        found(&diags),
        [d("EFF117", "pkg/cache.py", 46, "Cache.reset")],
        "{diags:#?}"
    );
}

#[test]
fn a_lock_naming_nothing_is_an_entry_that_matches_nothing() {
    let pyproject = CONTRACTS.replace("Cache._lock\"", "Cache._gone\"");
    let p = project("guarded_by_unmatched", &pyproject);
    let (_, stdout, stderr) = p.check(&["--select", "MUT201"]);
    let warning = (stderr.lines())
        .find(|l| l.contains("`guarded-by` entry"))
        .unwrap_or_default();
    assert_eq!(
        warning,
        "warning: `guarded-by` entry `pkg.cache.Cache._gone` of write-owners `cache` \
         (contract at pyproject.toml:4) names no attribute, method, or `__dict__` key of \
         `pkg.cache.Cache` in the analyzed files; `pkg.cache.Cache._cond` or \
         `pkg.cache.Cache._other` exist",
        "{stdout}{stderr}"
    );
}

#[test]
fn a_lock_that_is_no_attribute_or_module_name_is_a_configuration_error() {
    for lock in ["_LOCK", "pkg.state:", ":_LOCK"] {
        let pyproject = CONTRACTS.replace("\"pkg.state._LOCK\"", &format!("\"{lock}\""));
        let p = project("guarded_by_invalid", &pyproject);
        let (code, stdout, stderr) = p.check(&["--select", "MUT201"]);
        assert_eq!(code, 2, "{lock}: {stdout}{stderr}");
        assert!(
            stderr.contains(&format!(
                "invalid write-owners `registry` guarded-by `{lock}` (expected `Class.attr` or `module.NAME`)"
            )),
            "{stderr}"
        );
        assert!(
            stderr.contains("or as a module's name, `\"pkg.state._LOCK\"`"),
            "{stderr}"
        );
    }
}

/// A private helper heki sees no call of has no caller holding the lock for it: each such
/// helper's write holding none is reported, the second asking for the same lock as the first.
/// One every call of which holds the lock is allowed.
#[test]
fn private_helpers_with_no_call_holding_the_lock_are_reported() {
    let p = Project::new("guarded_by_uncalled");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/cache.py",
            "import threading\n\n\nclass Cache:\n    def __init__(self) -> None:\n\
             \x20       self._lock = threading.Lock()\n        self._entries: dict[str, int] = {}\n\
             \x20       self._hits = 0\n\n    def _clear_hits(self) -> None:\n        self._hits = 0\n\n\
             \x20   def _clear_entries(self) -> None:\n        self._entries = {}\n\n    def _bump(self) -> \
             None:\n        self._hits += 1\n\n    def hit(self) -> None:\n        with self._lock:\n\
             \x20           self._bump()\n",
        );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT201", "pkg/cache.py", 11, "Cache._clear_hits"),
            d("MUT201", "pkg/cache.py", 14, "Cache._clear_entries"),
            d("MUT201", "pkg/state.py", 15, "clear"),
        ],
        "{diags:#?}"
    );
}

/// A write in a generator that a helper iterates runs in the helper's call: with no lock held
/// at that call it is reported, in the function making the call.
#[test]
fn a_write_in_a_generator_a_helper_iterates_without_the_lock_is_reported() {
    let p = Project::new("guarded_by_iterated");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/cache.py",
            "import threading\n\n\ndef consume(items):\n    for _ in items:\n        pass\n\n\n\
             class Cache:\n    def __init__(self) -> None:\n        self._lock = threading.Lock()\n\
             \x20       self._entries: dict[str, int] = {}\n        self._hits = 0\n\n    def \
             _count(self):\n        self._hits += 1\n        yield 1\n\n    def count(self) -> None:\n\
             \x20       consume(self._count())\n",
        );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT201", "pkg/cache.py", 20, "Cache.count"),
            d("MUT201", "pkg/state.py", 15, "clear"),
        ],
        "{diags:#?}"
    );
}

/// A write in a generator that a helper iterates runs in the helper's call, inside the `with`
/// of the function making it: the lock held at that call covers the write.
#[test]
fn a_write_in_a_generator_a_helper_iterates_inside_the_lock_is_allowed() {
    let p = Project::new("guarded_by_iterated_locked");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/cache.py",
            r#"import threading
from collections.abc import Iterator


def consume(items: Iterator[int]) -> None:
    for _ in items:
        pass


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: dict[str, int] = {}
        self._hits = 0

    def _count(self) -> Iterator[int]:
        self._hits += 1
        yield self._hits

    def locked(self) -> None:
        with self._lock:
            consume(self._count())
"#,
        );
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT201"])),
        [d("MUT201", "pkg/state.py", 15, "clear")]
    );
}

/// A generator a plain function returns runs where the function's result is iterated: the
/// lock held there covers its writes, a lock of `self` only when the returned call passes the
/// function's own `self` and the function is called on the caller's. Reported: the generator
/// of another object, and the ones whose calls heki does not follow up to the `with` (returned
/// through two plain functions, or through a helper relaying it).
#[test]
fn a_write_in_a_generator_a_plain_function_returns_holds_the_lock_where_it_is_iterated() {
    let p = Project::new("guarded_by_returned_generator");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/util.py",
            "def drain(items):\n    for _ in items:\n        pass\n\n\n\
             def relay(items):\n    for item in items:\n        yield item\n",
        )
        .write(
            "pkg/cache.py",
            r#"import threading

from pkg.util import drain, relay


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: dict[str, int] = {}
        self._hits = 0
        self._peer = Cache()

    def _count(self):
        self._hits += 1
        yield self._hits

    def _made(self):
        return self._count()

    def _made_twice(self):
        return self._made()

    def _of_peer(self):
        return self._peer._count()

    def _relayed(self):
        return relay(self._count())

    def drained(self) -> None:
        with self._lock:
            drain(self._made())

    def looped(self) -> None:
        with self._lock:
            for _ in self._made():
                pass

    def peer(self) -> None:
        with self._lock:
            drain(self._of_peer())

    def twice(self) -> None:
        with self._lock:
            drain(self._made_twice())

    def relayed(self) -> None:
        with self._lock:
            for _ in self._relayed():
                pass
"#,
        );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT201", "pkg/cache.py", 40, "Cache.peer"),
            d("MUT201", "pkg/cache.py", 44, "Cache.twice"),
            d("MUT201", "pkg/cache.py", 48, "Cache.relayed"),
            d("MUT201", "pkg/state.py", 15, "clear"),
        ],
        "{diags:#?}"
    );
}

/// Two generators one helper call iterates are made by two calls at that call, which the chain
/// of their writes names alike: the lock of `self` held there covers the write of the one made
/// on `self`, and the write of the one made on `peer` is reported once, in either order.
#[test]
fn generators_one_helper_call_iterates_hold_the_lock_of_their_own_receivers() {
    let p = Project::new("guarded_by_iterated_pair");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/util.py",
            "def drain(first, second):\n    for _ in first:\n        pass\n    for _ in second:\n        pass\n",
        )
        .write(
            "pkg/cache.py",
            r#"import threading

from pkg.util import drain


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: dict[str, int] = {}
        self._hits = 0

    def _count(self):
        self._hits += 1
        yield self._hits

    def own(self) -> None:
        with self._lock:
            drain(self._count(), self._count())

    def both(self, peer: "Cache") -> None:
        with self._lock:
            drain(self._count(), peer._count())

    def swapped(self, peer: "Cache") -> None:
        with self._lock:
            drain(peer._count(), self._count())
"#,
        );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT201", "pkg/cache.py", 22, "Cache.both"),
            d("MUT201", "pkg/cache.py", 26, "Cache.swapped"),
            d("MUT201", "pkg/state.py", 15, "clear"),
        ],
        "{diags:#?}"
    );
}

/// A class attribute written through its class is a name of the class's namespace: `EFF117`
/// leaves it to the lock contract on it, which reports the write holding no lock.
#[test]
fn eff117_leaves_a_class_attribute_of_a_lock_contract_to_it() {
    let p = Project::new("guarded_by_class_attribute");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[[tool.heki.write-owners]]\nname = \"stats\"\n\
         targets = [\"pkg.stats.Stats.count\"]\nguarded-by = \"pkg.stats._LOCK\"\n",
    )
    .write("pkg/__init__.py", "")
    .write(
        "pkg/stats.py",
        "import threading\n\n_LOCK = threading.Lock()\n\n\nclass Stats:\n    count = 0\n\n\n\
         def work() -> None:\n    Stats.count += 1\n\n\ndef reset() -> None:\n    with _LOCK:\n\
         \x20       Stats.count = 0\n\n\ndef start() -> None:\n    \
         threading.Thread(target=work).start()\n    threading.Thread(target=reset).start()\n",
    );
    assert_eq!(
        found(&diagnostics(
            &p,
            &["--select", "EFF117", "--ignore", "MUT201"]
        )),
        [d("EFF117", "pkg/stats.py", 11, "work")]
    );
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT201,EFF117"])),
        [d("MUT201", "pkg/stats.py", 11, "work")]
    );
}

/// A one-file project `pkg/cache.py` with `source` under the contract `cache` on `targets`
/// guarded by `lock`.
fn cache_project(name: &str, source: &str, targets: &str, lock: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"pkg\"\n\n[[tool.heki.write-owners]]\nname = \"cache\"\ntargets = [{targets}]\nguarded-by = \"{lock}\"\n"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", source);
    p
}

const KEYED: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: dict[str, int] = {}

    def start(self) -> None:
        threading.Thread(target=self.run, daemon=True).start()

    def run(self) -> None:
        with self._lock:
            self._entries["a"] = 1
            self._entries["b"] = 1

    def put_a(self) -> None:
        self._entries["a"] = 2

    def put_b(self) -> None:
        self._entries["b"] = 2

    def close(self) -> None:
        self._entries.clear()
"#;

#[test]
fn eff117_keeps_the_writes_a_keyed_target_of_a_lock_contract_leaves_out() {
    let p = cache_project(
        "guarded_by_keyed",
        KEYED,
        r#"'pkg.cache.Cache._entries["a"]'"#,
        "pkg.cache.Cache._lock",
    );
    let diags = diagnostics(&p, &["--select", "MUT201,EFF117"]);
    assert_eq!(
        found(&diags),
        [
            d("EFF117", "pkg/cache.py", 21, "Cache.put_b"),
            d("EFF117", "pkg/cache.py", 24, "Cache.close"),
            d("MUT201", "pkg/cache.py", 18, "Cache.put_a"),
        ],
        "{diags:#?}"
    );
}

const TYPED: &str = r#"import threading

_LOCK = threading.Lock()


class Cache:
    def __init__(self) -> None:
        self._entries: dict[str, int] = {}


def reset(cache: Cache) -> None:
    with _LOCK:
        cache._entries = {}


def put(cache: Cache) -> None:
    with _LOCK:
        cache._entries["a"] = 1


def bare(cache: Cache) -> None:
    cache._entries = {}
"#;

#[test]
fn a_write_through_a_typed_parameter_holding_the_module_lock_is_allowed() {
    let p = cache_project(
        "guarded_by_typed",
        TYPED,
        "\"pkg.cache.Cache._entries\"",
        "pkg.cache._LOCK",
    );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [d("MUT201", "pkg/cache.py", 22, "bare")],
        "{diags:#?}"
    );
}

const CONDITION: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._cond = threading.Condition(self._lock)
        self._entries: dict[str, int] = {}

    def wait_put(self, key: str) -> None:
        with self._cond:
            self._entries[key] = 0

    def put(self, key: str) -> None:
        with self._lock:
            self._entries[key] = 0

    def _bump(self, key: str) -> None:
        self._entries[key] = 1

    def bump(self, key: str) -> None:
        with self._cond:
            self._bump(key)

    def bare(self, key: str) -> None:
        self._entries[key] = 2
"#;

#[test]
fn a_contract_naming_a_condition_is_held_by_the_lock_it_is_made_on() {
    let p = cache_project(
        "guarded_by_condition",
        CONDITION,
        "\"pkg.cache.Cache._entries\"",
        "pkg.cache.Cache._cond",
    );
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    assert_eq!(
        found(&diags),
        [d("MUT201", "pkg/cache.py", 26, "Cache.bare")],
        "{diags:#?}"
    );
}
