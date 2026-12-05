//! `guarded-by` on `write-owners` end to end: a write of a target holding the lock the contract
//! names is allowed, one holding none of it is reported (`MUT201`). Reported: a write holding no
//! lock, holding another lock, a private helper's write called without the lock, a write through
//! an alias of the container, a module global. Allowed: a write holding the lock, under nested
//! locks, under a condition made on the lock, after a helper returning holding it, in a private
//! helper every caller of which holds it, by an `allowed-writers` function, in the constructor.
//! `EFF117` leaves the state to the contract. A lock naming nothing and a malformed one.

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
targets = ["pkg.state:_REGISTRY"]
guarded-by = "pkg.state:_LOCK"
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
        "`clear` writes `pkg.state:_REGISTRY` (under `global`) holding no `pkg.state:_LOCK`, \
         the lock of `registry`",
        "{clear:#?}"
    );
}

#[test]
fn eff117_leaves_the_state_of_a_lock_contract_to_it() {
    let plain = CONTRACTS.replace("guarded-by = \"pkg.cache.Cache._lock\"\n", "");
    let p = project("guarded_by_eff117", &plain);
    let diags = diagnostics(&p, &["--select", "EFF117"]);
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
    let pyproject = CONTRACTS.replace("\"pkg.state:_LOCK\"", "\"_LOCK\"");
    let p = project("guarded_by_invalid", &pyproject);
    let (code, stdout, stderr) = p.check(&["--select", "MUT201"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("invalid write-owners `registry` guarded-by `_LOCK`"),
        "{stderr}"
    );
}
