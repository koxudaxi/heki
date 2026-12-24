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

/// `acquire()` calls that may return without the lock, and what the code does with the result.
const TIMED: &str = r#"import threading


class Meter:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._slots = threading.Semaphore(1)
        self._total = 0
        self._used = 0

    def unused(self) -> None:
        self._lock.acquire(timeout=1)
        self._total += 1
        self._lock.release()

    def stored(self) -> None:
        ok = self._lock.acquire(timeout=1)
        self._total += 1
        if ok:
            self._lock.release()

    def wrong_branch(self) -> None:
        if self._lock.acquire(False):
            self._lock.release()
        else:
            self._total += 1

    def not_none(self) -> None:
        if self._lock.acquire(timeout=1) is not None:
            self._total += 1

    def either(self, force: bool) -> None:
        ok = self._lock.acquire(timeout=1)
        if ok or force:
            self._total += 1

    def neither(self, stop: bool) -> None:
        ok = self._lock.acquire(timeout=1)
        if not (ok and stop):
            self._total += 1

    def variable(self, limit: float) -> None:
        self._lock.acquire(timeout=limit)
        self._total += 1

    def again_after_release(self) -> None:
        ok = self._lock.acquire(timeout=1)
        if ok:
            self._lock.release()
        if ok:
            self._total += 1

    def _try(self) -> bool:
        return self._lock.acquire(timeout=1)

    def through_result(self) -> None:
        self._try()
        self._total += 1

    def slot_without_wait(self) -> None:
        self._slots.acquire(timeout=-1)
        self._used += 1

    def returned(self) -> None:
        if not self._lock.acquire(timeout=1):
            return
        self._total += 1
        self._lock.release()

    def raised(self) -> None:
        got = self._lock.acquire(True, 1.0)
        if not got:
            raise TimeoutError
        self._total += 1
        self._lock.release()

    def walrus(self) -> None:
        if ok := self._lock.acquire(timeout=1):
            self._total += 1
            self._lock.release()
        print(ok)

    def asserted(self) -> None:
        assert self._lock.acquire(timeout=1)
        self._total += 1

    def spin(self) -> None:
        while not self._lock.acquire(timeout=1):
            pass
        self._total += 1

    def both(self, ready: bool) -> None:
        ok = self._lock.acquire(timeout=1)
        if ok and ready:
            self._total += 1

    def left_early(self, stop: bool) -> None:
        ok = self._lock.acquire(timeout=1)
        if not ok or stop:
            return
        self._total += 1

    def blocking(self) -> None:
        self._lock.acquire(blocking=True)
        self._total += 1

    def no_limit(self) -> None:
        self._lock.acquire(timeout=-1)
        self._total += 1

    def tried_first(self) -> None:
        if not self._lock.acquire(blocking=False):
            print("waiting")
            self._lock.acquire()
        self._total += 1
        self._lock.release()

    def retried(self) -> None:
        got = False
        for _ in range(3):
            got = self._lock.acquire(timeout=1)
            if got:
                break
        if got:
            self._total += 1

    def in_finally(self) -> None:
        got = self._lock.acquire(timeout=1)
        try:
            if got:
                self._total += 1
        finally:
            if got:
                self._lock.release()

    def slot(self) -> None:
        self._slots.acquire(timeout=None)
        self._used += 1

    def too_many(self) -> None:
        self._lock.acquire(True, -1, 1)
        self._total = 0

    def unknown_keyword(self) -> None:
        self._lock.acquire(wait=True)
        self._total = 0

    def given_twice(self) -> None:
        self._lock.acquire(True, blocking=True)
        self._total = 0
"#;

/// CPython (`Lock.acquire`, `Semaphore.acquire`): `acquire(False)` and an `acquire` with a
/// timeout may return `False` without the lock, and `timeout=-1` waits for a lock and returns
/// at once for a semaphore, whose `timeout=None` waits.
#[test]
fn a_timed_acquire_holds_the_lock_only_where_it_succeeded() {
    let p = Project::new("wo_guard_timed");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.write-owners]]
name = "total"
targets = ["pkg.meter.Meter._total"]
guarded-by = "pkg.meter.Meter._lock"

[[tool.heki.write-owners]]
name = "used"
targets = ["pkg.meter.Meter._used"]
guarded-by = "pkg.meter.Meter._slots"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/meter.py", TIMED);
    let reported: Vec<(u64, String)> = found(&diagnostics(&p, &["--select", "MUT201"]))
        .into_iter()
        .map(|(_, _, line, qualname)| (line, qualname))
        .collect();
    let line = |n: u64, method: &str| (n, format!("Meter.{method}"));
    assert_eq!(
        reported,
        [
            line(13, "unused"),
            line(18, "stored"),
            line(26, "wrong_branch"),
            line(30, "not_none"),
            line(35, "either"),
            line(40, "neither"),
            line(44, "variable"),
            line(51, "again_after_release"),
            line(58, "through_result"),
            line(62, "slot_without_wait"),
            line(142, "too_many"),
            line(146, "unknown_keyword"),
            line(150, "given_twice"),
        ]
    );
}

/// Writes of an object under its own lock: the object the lock is read from is the one written.
const OWN_LOCK: &str = r#"import threading
import typing
from collections.abc import Callable


class Cache:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.changed = threading.Condition(self.lock)
        self.guard = threading.Lock()
        self.data: list[int] = []
        self._size = 0

    @property
    def size(self) -> int:
        return self._size

    @size.setter
    def size(self, value: int) -> None:
        with self.lock:
            self._size = value

    def later(self) -> Callable[[], None]:
        def run() -> None:
            with self.lock:
                self.data.append(1)

        return run


class App:
    def __init__(self, cache: Cache) -> None:
        self.cache = cache

    def by_attribute(self) -> None:
        with self.cache.lock:
            self.cache.data.append(1)

    def by_local(self) -> None:
        cache = self.cache
        with cache.lock:
            self.cache.data = []


SHARED = Cache()


def parameter(cache: Cache) -> None:
    with cache.lock:
        cache.data.append(1)


def alias(cache: Cache) -> None:
    lock = cache.lock
    same = cache
    with lock:
        same.data = []


def cast(value: object) -> None:
    cache = typing.cast(Cache, value)
    with cache.lock:
        cache.data.clear()


def local() -> None:
    cache = Cache()
    print(cache)
    with cache.lock:
        cache.data.append(1)


def loop(caches: list[Cache]) -> None:
    for cache in caches:
        with cache.lock:
            cache.data.append(1)


def module_global() -> None:
    with SHARED.lock:
        SHARED.data.append(1)


def condition(cache: Cache) -> None:
    with cache.changed:
        cache.data.append(1)


def taken(cache: Cache) -> None:
    cache.lock.acquire()
    try:
        cache.data.append(1)
    finally:
        cache.lock.release()


def _fill(cache: Cache) -> None:
    with cache.lock:
        cache.data.append(1)


def through_private(cache: Cache) -> None:
    _fill(cache)
"#;

/// Writes of one object under the lock of another, or of one the names may not both mean.
const OTHER_LOCK: &str = r#"from pkg.cache import SHARED, App, Cache


def another(a: Cache, b: Cache) -> None:
    with b.lock:
        a.data.append(1)


def rebound(cache: Cache, other: Cache) -> None:
    with cache.lock:
        cache = other
        cache.data.append(1)


def one_of_two(a: Cache, b: Cache, first: bool) -> None:
    cache = a if first else b
    with a.lock:
        cache.data.append(1)


def read_again(app: App, other: Cache) -> None:
    with app.cache.lock:
        app.cache = other
        app.cache.data.append(1)


def not_its_lock(cache: Cache) -> None:
    with cache.guard:
        cache.data.append(1)


def after(cache: Cache) -> None:
    with cache.lock:
        pass
    cache.data.append(1)


def shared_for_parameter(cache: Cache) -> None:
    with SHARED.lock:
        cache.data.append(1)


def next_in_loop(caches: list[Cache]) -> None:
    held = caches[0]
    with held.lock:
        for cache in caches:
            cache.data.append(1)


def _fill(cache: Cache, other: Cache) -> None:
    with other.lock:
        cache.data.append(1)


def through_private(a: Cache, b: Cache) -> None:
    _fill(a, b)


def _extend(a: list[int], b: list[int]) -> None:
    a.append(1)
    b.append(1)


def two_objects(a: Cache, b: Cache) -> None:
    with a.lock:
        _extend(a.data, b.data)


def one_statement(a: Cache, b: Cache) -> None:
    with a.lock:
        a.data = b.data = []


CURRENT: Cache = Cache()


def rebound_global(other: Cache) -> None:
    global CURRENT
    with CURRENT.lock:
        CURRENT = other
        CURRENT.data.append(1)
"#;

fn own_lock_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.write-owners]]
name = "data"
targets = ["pkg.cache.Cache.data", "pkg.cache.Cache._size"]
guarded-by = "pkg.cache.Cache.lock"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", OWN_LOCK);
    p
}

#[test]
fn the_lock_of_the_written_object_guards_it() {
    let p = own_lock_project("wo_guard_own");
    assert_eq!(found(&diagnostics(&p, &["--select", "MUT201"])), []);
}

/// A second name is the same object only while nothing rebinds the name or the attribute it was
/// read by: `with cache.lock: cache = other` then writes an object whose lock is free.
#[test]
fn a_lock_of_another_object_guards_nothing() {
    let p = own_lock_project("wo_guard_other");
    p.write("pkg/other.py", OTHER_LOCK);
    let reported: Vec<(u64, String)> = found(&diagnostics(&p, &["--select", "MUT201"]))
        .into_iter()
        .map(|(_, _, line, qualname)| (line, qualname))
        .collect();
    let line = |n: u64, function: &str| (n, function.to_owned());
    assert_eq!(
        reported,
        [
            line(6, "another"),
            line(12, "rebound"),
            line(18, "one_of_two"),
            line(24, "read_again"),
            line(29, "not_its_lock"),
            line(35, "after"),
            line(40, "shared_for_parameter"),
            line(47, "next_in_loop"),
            line(56, "through_private"),
            line(66, "two_objects"),
            line(71, "one_statement"),
            line(81, "rebound_global"),
        ]
    );
}

/// `lock or threading.Lock()` has no type heki knows, and a class with a base outside the
/// project may bind its lock in a method the base calls.
const NAMED_LOCK: &str = r#"import asyncio
import threading

import vendor


class Given:
    def __init__(self, lock=None) -> None:
        self._lock = lock or threading.Lock()
        self._other = lock or threading.Lock()
        self.items: dict[str, int] = {}

    def put(self) -> None:
        with self._lock:
            self.items["a"] = 1

    def tried(self) -> None:
        if self._lock.acquire(timeout=1):
            self.items["a"] = 1
            self._lock.release()

    def unlocked(self) -> None:
        self.items["a"] = 1

    def other(self) -> None:
        with self._other:
            self.items["a"] = 1

    def failed(self) -> None:
        self._lock.acquire(timeout=1)
        self.items["a"] = 1


class Late(vendor.Queue):
    def _init(self, size: int) -> None:
        self._lock = threading.Lock()

    def put_one(self) -> None:
        with self._lock:
            self.items = {}


class NoLock:
    def __init__(self) -> None:
        self._lock = asyncio.Lock()
        self.items: dict[str, int] = {}

    async def put(self) -> None:
        await self._lock.acquire()
        self.items["a"] = 1


def put(given: Given) -> None:
    with given._lock:
        given.items["a"] = 1


class Pool:
    _lock = threading.Lock()
    _ready = False

    @classmethod
    def warm(cls) -> None:
        with cls._lock:
            cls._ready = True

    def named(self) -> None:
        with Pool._lock:
            Pool._ready = True

    @classmethod
    def cold(cls) -> None:
        cls._ready = False
"#;

#[test]
fn an_attribute_the_contract_names_is_a_lock_while_its_type_is_unknown() {
    let p = Project::new("wo_guard_named");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.write-owners]]
name = "given"
targets = ["pkg.box.Given.items"]
guarded-by = "pkg.box.Given._lock"

[[tool.heki.write-owners]]
name = "late"
targets = ["pkg.box.Late.items"]
guarded-by = "pkg.box.Late._lock"

[[tool.heki.write-owners]]
name = "no-lock"
targets = ["pkg.box.NoLock.items"]
guarded-by = "pkg.box.NoLock._lock"

[[tool.heki.write-owners]]
name = "pool"
targets = ["pkg.box.Pool._ready"]
guarded-by = "pkg.box.Pool._lock"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/box.py", NAMED_LOCK);
    let reported: Vec<(u64, String)> = found(&diagnostics(&p, &["--select", "MUT201"]))
        .into_iter()
        .map(|(_, _, line, qualname)| (line, qualname))
        .collect();
    let line = |n: u64, method: &str| (n, method.to_owned());
    assert_eq!(
        reported,
        [
            line(23, "Given.unlocked"),
            line(27, "Given.other"),
            line(31, "Given.failed"),
            line(50, "NoLock.put"),
            line(73, "Pool.cold"),
        ]
    );
}

/// Private helpers writing the object they are handed, called holding its lock or not.
const HANDED: &str = r#"from pkg.cache import Cache


def _fill(cache: Cache) -> None:
    cache.data.append(1)


def _fill_twice(first: int, cache: Cache) -> None:
    _fill(cache)


def _clear(values: list[int]) -> None:
    values.clear()


def _reset(cache) -> None:
    cache.data = []


async def _later(cache: Cache) -> None:
    cache.data.append(1)


class Holder:
    def __init__(self, cache: Cache) -> None:
        self.cache = cache

    def _evict(self, values: list[int]) -> None:
        values.clear()

    def by_attribute(self) -> None:
        with self.cache.lock:
            _fill(self.cache)

    def of_attribute(self) -> None:
        with self.cache.lock:
            self._evict(self.cache.data)

    def of_other(self, other: Cache) -> None:
        with self.cache.lock:
            self._evict(other.data)


def held(cache: Cache) -> None:
    with cache.lock:
        _fill(cache)


def held_by_name(cache: Cache) -> None:
    with cache.lock:
        _fill(cache=cache)


def held_twice(cache: Cache) -> None:
    with cache.lock:
        _fill_twice(1, cache)


def held_untyped(cache: Cache) -> None:
    with cache.lock:
        _reset(cache)


async def held_awaited(cache: Cache) -> None:
    with cache.lock:
        await _later(cache)


def other_lock(cache: Cache, other: Cache) -> None:
    with other.lock:
        _fill(cache)


def not_held(cache: Cache) -> None:
    _fill(cache)


def one_of_two(a: Cache, b: Cache) -> None:
    with a.lock:
        _clear(a.data)
        _clear(b.data)


def other_untyped(cache: Cache, other: Cache) -> None:
    with other.lock:
        _reset(cache)


async def awaited_after(cache: Cache) -> None:
    with cache.lock:
        later = _later(cache)
    await later


def on_one_path(cache: Cache, locked: bool) -> None:
    if locked:
        with cache.lock:
            _fill(cache)
    else:
        _fill(cache)
"#;

#[test]
fn a_private_helper_holds_the_lock_of_the_object_it_is_handed() {
    let p = own_lock_project("wo_guard_handed");
    p.write("pkg/handed.py", HANDED);
    let reported: Vec<(u64, String)> = found(&diagnostics(&p, &["--select", "MUT201"]))
        .into_iter()
        .map(|(_, _, line, qualname)| (line, qualname))
        .collect();
    let line = |n: u64, function: &str| (n, function.to_owned());
    assert_eq!(
        reported,
        [
            line(41, "Holder.of_other"),
            line(71, "other_lock"),
            line(75, "not_held"),
            line(81, "one_of_two"),
            line(86, "other_untyped"),
            line(92, "awaited_after"),
            line(100, "on_one_path"),
        ]
    );
}

/// Accesses under a lock of the very object, of another one, and of none, each unlocked one
/// marked. `under_one_of_two` may write `SHARED`, `failed_in_finally` returns past the failed
/// `acquire()` through the same `finally`, and each read of `App.cache` gives another object.
const VERY_OBJECT: &str = r#"import threading
from functools import cached_property


class Cache:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.other = threading.Lock()
        self.data: list[int] = []


SHARED = Cache()


class App:
    def __init__(self) -> None:
        self.caches = [Cache()]
        self.own = Cache()

    @property
    def cache(self) -> Cache:
        return self.caches.pop()

    @property
    def main(self) -> Cache:
        return self.own

    @property
    def current(self) -> Cache:
        return self.cache

    @property
    def first(self) -> Cache:
        return self.main

    @cached_property
    def kept(self) -> Cache:
        return self.caches.pop()

    @property
    def last(self) -> Cache:
        return self.kept


class Caches:
    shared = Cache()


def _reset(c: Cache, flag: bool) -> None:
    x = c if flag else SHARED
    x.data = []


def _length(c: Cache, flag: bool) -> int:
    x = c if flag else SHARED
    return len(x.data)


def under_one_of_two(c: Cache, flag: bool) -> None:
    with c.lock:
        _reset(c, flag)  # unlocked
        _length(c, flag)  # unlocked


def _fill(c: Cache) -> None:
    c.data = []


def _count(c: Cache) -> int:
    return len(c.data)


def failed_in_finally(c: Cache) -> None:
    try:
        if not c.lock.acquire(timeout=1):
            return
    finally:
        _fill(c)  # unlocked
        _count(c)  # unlocked


def written_in_finally(c: Cache) -> None:
    try:
        if not c.lock.acquire(timeout=1):
            return
    finally:
        c.data = []  # unlocked
        print(c.data)  # unlocked


def one_attempt_untested(c: Cache, wait: bool) -> None:
    if wait:
        c.lock.acquire()
    else:
        c.lock.acquire(timeout=1)
    c.data = []  # unlocked
    print(c.data)  # unlocked
    c.lock.release()


def taken_by_the_caller(c: Cache) -> None:
    while len(c.data) > 1:
        c.data = []
    c.lock.release()


def one_of_two_released(a: Cache, b: Cache, flag: bool) -> None:
    a.lock.acquire()
    b.lock.acquire()
    free = a if flag else b
    free.lock.release()
    a.data = []  # unlocked
    print(b.data)  # unlocked


def _itself(c: Cache) -> Cache:
    return c


def handed_back(c: Cache) -> None:
    with c.lock:
        same = _itself(_itself(c))
        same.data = []
        same = _itself(_itself(_itself(_itself(_itself(same)))))
        same = _itself(_itself(_itself(_itself(_itself(same)))))
        same = _itself(_itself(_itself(_itself(_itself(same)))))
        same.data = []  # unlocked


def waits_by_number(c: Cache) -> None:
    c.lock.acquire(1)
    c.data = []
    c.lock.release()
    c.lock.acquire(blocking=1)
    print(c.data)
    c.lock.release()
    c.lock.acquire(0)
    c.data = []  # unlocked
    c.lock.release()


def other_released(a: Cache) -> None:
    with a.lock:
        a.other.release()
        a.data = []
        print(a.data)


def getter(app: App) -> None:
    with app.cache.lock:
        app.cache.data = []  # unlocked
        print(app.cache.data)  # unlocked


def handed_out(app: App) -> None:
    with app.main.lock:
        app.own.data = []
        print(app.main.data)


def getter_of_a_getter(app: App) -> None:
    with app.current.lock:
        app.current.data = []  # unlocked
        print(app.current.data)  # unlocked


def handed_out_twice(app: App) -> None:
    with app.first.lock:
        app.own.data = []
        print(app.first.data)


def handed_out_and_kept(app: App) -> None:
    with app.last.lock:
        app.kept.data = []
        print(app.last.data)


def of_a_class() -> None:
    with Caches.shared.lock:
        Caches.shared.data = []
        print(SHARED.data)  # unlocked


def _fill_and_free(c: Cache) -> None:
    c.data = []
    print(c.data)
    c.lock.release()


def _free_and_fill(c: Cache) -> None:
    c.lock.release()
    c.data = []


def _free_and_count(c: Cache) -> None:
    c.lock.release()
    print(c.data)


def _free_and_hand_on(c: Cache) -> None:
    c.lock.release()
    _fill(c)


def _free_and_ask(c: Cache) -> None:
    c.lock.release()
    _count(c)


def freed_by_a_helper(c: Cache) -> None:
    c.lock.acquire()
    _fill_and_free(c)
    c.lock.acquire()
    _free_and_fill(c)  # unlocked
    c.lock.acquire()
    _free_and_count(c)  # unlocked
    c.lock.acquire()
    _free_and_hand_on(c)  # unlocked
    c.lock.acquire()
    _free_and_ask(c)  # unlocked


def another_lock(c: Cache, lock, make_lock) -> None:
    with lock:
        c.data = []  # unlocked
    with make_lock():
        c.data = []  # unlocked


def one_evaluation(app: App) -> None:
    cache = app.cache
    with cache.lock:
        cache.data = []
        print(cache.data)


def indirect(c: Cache) -> None:
    with c.lock:
        print(getattr(c, "data"))
        print(hasattr(c, "data"))
        print(c.__dict__["data"])
        print(object.__getattribute__(c, "data"))


def indirect_unlocked(c: Cache) -> None:
    print(getattr(c, "data"))  # unlocked


class Meter:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.data: list[int] = []

    def _take(self) -> None:
        self.lock.acquire()

    def later_attempt(self) -> None:
        ok = self.lock.acquire(False)
        if ok:
            self.lock.release()
        self.lock.acquire(False)
        if ok:
            self.data = []  # unlocked

    def taken_by_helper(self) -> None:
        self._take()
        self.data = []
        self.lock.release()
        if self.lock.acquire(False):
            self.lock.release()

    def is_true(self) -> None:
        if self.lock.acquire(timeout=1) is True:
            self.data = []

    def equals_true(self) -> None:
        ok = self.lock.acquire(timeout=1)
        if ok == True:
            self.data = []

    def is_false(self) -> None:
        if self.lock.acquire(timeout=1) is False:
            return
        self.data = []

    def not_equal_false(self) -> None:
        if False != self.lock.acquire(timeout=1):
            self.data = []

    def is_not_true(self) -> None:
        if self.lock.acquire(timeout=1) is not True:
            self.data = []  # unlocked

    def equals_one(self) -> None:
        if self.lock.acquire(timeout=1) == 2:
            return
        self.data = []  # unlocked

    def one_of_two(self, other: "Meter", flag: bool) -> None:
        x = self if flag else other
        with self.lock:
            x.data = []  # unlocked
            print(x.data)  # unlocked

    def _set(self) -> None:
        self.data = []

    def _show(self) -> None:
        print(self.data)

    def _free_and_set(self) -> None:
        self.lock.release()
        self._set()

    def _free_and_show(self) -> None:
        self.lock.release()
        self._show()

    def freed_by_a_helper(self) -> None:
        self.lock.acquire()
        self._set()
        self._show()
        self._free_and_set()  # unlocked
        self.lock.acquire()
        self._free_and_show()  # unlocked
"#;

/// The lock the contract names is one of `App`; `Cache`, whose state it guards, has a lock of its
/// own under the same name, and so has every object of `Memory`.
const LOCK_OF_ANOTHER_CLASS: &str = r#"import threading
from collections.abc import Callable


class App:
    lock = threading.Lock()


class Cache:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.data: list[int] = []

    def own(self) -> None:
        with self.lock:
            self.data = []  # unlocked
            print(self.data)  # unlocked

    def later(self) -> Callable[[], None]:
        def run() -> None:
            with self.lock:
                self.data = []  # unlocked

        return run


class Memory(Cache):
    pass


def of_cache(c: Cache) -> None:
    with c.lock:
        c.data = []  # unlocked
        print(c.data)  # unlocked


def _fill(c: Cache) -> None:
    c.data = []


def through_helper(m: Memory) -> None:
    with m.lock:
        _fill(m)  # unlocked


def of_app(c: Cache) -> None:
    with App.lock:
        c.data = []
        print(c.data)
"#;

#[test]
fn a_lock_of_the_same_name_in_another_class_guards_nothing() {
    let p = Project::new("wo_guard_lock_of_another_class");
    let contract = |owners: &str| {
        format!(
            "\n[[tool.heki.{owners}]]\nname = \"data\"\ntargets = [\"pkg.cache.Cache.data\"]\nguarded-by = \"pkg.cache.App.lock\"\n"
        )
    };
    let contracts = ["write-owners", "read-owners"].map(contract).concat();
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"pkg\"\n{contracts}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", LOCK_OF_ANOTHER_CLASS);
    let diags = diagnostics(&p, &["--select", "MUT201,MUT203"]);
    let mut lines: Vec<u64> = found(&diags).into_iter().map(|(_, _, n, _)| n).collect();
    lines.sort_unstable();
    assert_eq!(lines, unlocked_lines(LOCK_OF_ANOTHER_CLASS), "{diags:#?}");
}

/// A dictionary guarded by its own lock, changed by helpers it is handed to.
const OWN_ITEMS: &str = r#"import threading


def _clear(items) -> None:
    items.clear()


class Bucket(dict):
    def __init__(self) -> None:
        self.lock = threading.Lock()

    def empty(self) -> None:
        with self.lock:
            _clear(self)

    def empty_another(self, other: "Bucket") -> None:
        with self.lock:
            _clear(other)  # unlocked


class Store:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.bucket = Bucket()

    def empty(self) -> None:
        with self.bucket.lock:
            _clear(self.bucket)

    def empty_under_its_own(self) -> None:
        with self.lock:
            _clear(self.bucket)  # unlocked


def empty(b: Bucket) -> None:
    with b.lock:
        _clear(b)
    _clear(b)  # unlocked
"#;

#[test]
fn a_helper_changes_the_items_of_an_object_under_the_lock_of_that_object() {
    let p = Project::new("wo_guard_own_items");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[[tool.heki.write-owners]]\nname = \"items\"\ntargets = [\"pkg.cache.Bucket[*]\"]\nguarded-by = \"pkg.cache.Bucket.lock\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", OWN_ITEMS);
    let diags = diagnostics(&p, &["--select", "MUT201"]);
    let lines: Vec<u64> = found(&diags).into_iter().map(|(_, _, n, _)| n).collect();
    assert_eq!(lines, unlocked_lines(OWN_ITEMS), "{diags:#?}");
}

/// The lines of `source` marked `# unlocked`.
fn unlocked_lines(source: &str) -> Vec<u64> {
    let marked = source.lines().zip(1..);
    (marked.filter(|(line, _)| line.ends_with("# unlocked")))
        .map(|(_, n)| n)
        .collect()
}

#[test]
fn a_lock_guards_the_very_object_it_was_read_from_on_every_path() {
    let p = Project::new("wo_guard_very_object");
    let contract = |owners: &str, class: &str| {
        format!(
            "\n[[tool.heki.{owners}]]\nname = \"{class} {owners}\"\ntargets = [\"pkg.cache.{class}.data\"]\nguarded-by = \"pkg.cache.{class}.lock\"\n"
        )
    };
    let contracts: String = (["Cache", "Meter"].iter())
        .flat_map(|class| ["write-owners", "read-owners"].map(|owners| contract(owners, class)))
        .collect();
    p.write(
        "pyproject.toml",
        &format!("[project]\nname = \"pkg\"\n{contracts}"),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", VERY_OBJECT);
    let diags = diagnostics(&p, &["--select", "MUT201,MUT203"]);
    let mut lines: Vec<u64> = found(&diags)
        .into_iter()
        .map(|(_, _, line, _)| line)
        .collect();
    lines.sort_unstable();
    assert_eq!(lines, unlocked_lines(VERY_OBJECT), "{diags:#?}");
}
