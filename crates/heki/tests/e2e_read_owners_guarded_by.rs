//! `guarded-by` on `read-owners` end to end: a read of a target holding the lock the contract
//! names is allowed, one holding none of it is reported (`MUT203`). Reported: an iteration
//! holding no lock, a read holding another lock, a private helper's read called without the
//! lock, a read in a lambda made inside `with` (it runs when it is called), a read after the
//! lock is released, a module's name read from another module without its lock. Allowed: a read
//! holding the lock, under nested locks, under a condition made on the lock, after a helper
//! returning holding it, in a private helper every caller of which holds it, by an
//! `allowed-readers` function, in the constructor, and a module's name read holding its lock,
//! itself or through the call of a private helper, and a read in a generator a helper iterates
//! (or a plain function returns) holding the lock where it runs. A contract naming a condition,
//! held under the condition and under the lock it is made on, and a symbol outside the project
//! read holding a module lock. A lock naming nothing, a malformed one, and a malformed target.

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
        self._size = len(self._entries)

    def get(self, key: str) -> int | None:
        with self._lock:
            return self._entries.get(key)

    def keys(self) -> list[str]:
        out = []
        for key in self._entries:
            out.append(key)
        return out

    def nested(self) -> int:
        with self._other:
            with self._lock:
                return len(self._entries)

    def wait_size(self) -> int:
        with self._cond:
            return len(self._entries)

    def _acquire(self) -> None:
        self._lock.acquire()

    def taken(self) -> int:
        self._acquire()
        try:
            return len(self._entries)
        finally:
            self._lock.release()

    def _count(self) -> int:
        return len(self._entries)

    def count(self) -> int:
        with self._lock:
            return self._count()

    def _peek(self) -> int:
        return len(self._entries)

    def peek(self) -> int:
        return self._peek()

    def under_other(self) -> int:
        with self._other:
            return len(self._entries)

    def deferred(self):
        with self._lock:
            return lambda: len(self._entries)

    def snapshot(self) -> dict[str, int]:
        return dict(self._entries)

    def after(self) -> int:
        with self._lock:
            pass
        return len(self._entries)
"#;

const STATE: &str = r#"import threading

_LOCK = threading.Lock()
_REGISTRY: dict[str, int] = {}
"#;

const NAMES: &str = r#"from pkg import state


def names() -> list[str]:
    with state._LOCK:
        return list(state._REGISTRY)


def unlocked() -> list[str]:
    return list(state._REGISTRY)


def _count() -> int:
    return len(state._REGISTRY)


def counted() -> int:
    with state._LOCK:
        return _count()
"#;

const CONTRACTS: &str = r#"[project]
name = "pkg"

[[tool.heki.read-owners]]
name = "cache"
targets = ["pkg.cache.Cache._entries"]
guarded-by = "pkg.cache.Cache._lock"
allowed-readers = ["Cache.snapshot"]

[[tool.heki.read-owners]]
name = "registry"
targets = ["pkg.state._REGISTRY"]
guarded-by = "pkg.state._LOCK"
"#;

fn project(name: &str, pyproject: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", pyproject)
        .write("pkg/__init__.py", "")
        .write("pkg/cache.py", CACHE)
        .write("pkg/state.py", STATE)
        .write("pkg/names.py", NAMES);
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
fn a_read_holding_no_lock_of_the_contract_is_reported() {
    let p = project("guarded_by_reads", CONTRACTS);
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    assert_eq!(
        found(&diags),
        [
            d("MUT203", "pkg/cache.py", 18, "Cache.keys"),
            d("MUT203", "pkg/cache.py", 52, "Cache.peek"),
            d("MUT203", "pkg/cache.py", 56, "Cache.under_other"),
            d(
                "MUT203",
                "pkg/cache.py",
                60,
                "Cache.deferred.<locals>.<lambda>"
            ),
            d("MUT203", "pkg/cache.py", 68, "Cache.after"),
            d("MUT203", "pkg/names.py", 10, "unlocked"),
        ],
        "{diags:#?}"
    );
    let keys = &diags[0];
    assert_eq!(
        keys["message"],
        "`Cache.keys` reads `pkg.cache.Cache._entries` (by attribute) holding no \
         `pkg.cache.Cache._lock`, the lock of `cache`",
        "{keys:#?}"
    );
    let help = keys["help"].as_str().unwrap();
    assert!(
        help.starts_with("hold `pkg.cache.Cache._lock`"),
        "{keys:#?}"
    );
    let unlocked = &diags[5];
    assert_eq!(
        unlocked["message"],
        "`unlocked` reads `pkg.state._REGISTRY` (by attribute) holding no `pkg.state._LOCK`, \
         the lock of `registry`",
        "{unlocked:#?}"
    );
}

/// A read in a generator that a helper in another module iterates runs in the helper's call:
/// allowed when that call holds the lock, reported when it holds none.
#[test]
fn a_read_in_a_generator_a_helper_iterates_holds_the_lock_of_the_helpers_call() {
    let p = Project::new("guarded_by_reads_iterated");
    p.write("pyproject.toml", CONTRACTS)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write(
            "pkg/util.py",
            "def drain(items):\n    for _ in items:\n        pass\n",
        )
        .write(
            "pkg/cache.py",
            r#"import threading

from pkg.util import drain


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._entries: dict[str, int] = {}

    def _keys(self):
        yield from self._entries

    def _made(self):
        return self._keys()

    def locked(self) -> None:
        with self._lock:
            drain(self._keys())

    def made_locked(self) -> None:
        with self._lock:
            drain(self._made())

    def unlocked(self) -> None:
        drain(self._keys())
"#,
        );
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    assert_eq!(
        found(&diags),
        [d("MUT203", "pkg/cache.py", 26, "Cache.unlocked")],
        "{diags:#?}"
    );
}

#[test]
fn the_message_of_the_contract_is_the_help_of_its_reports() {
    let pyproject = CONTRACTS.replace(
        "allowed-readers = [\"Cache.snapshot\"]\n",
        "allowed-readers = [\"Cache.snapshot\"]\nmessage = \"read the entries under the lock\"\n",
    );
    let p = project("guarded_by_reads_message", &pyproject);
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    let help = diags[0]["help"].as_str().unwrap();
    assert!(
        help.starts_with("read the entries under the lock"),
        "{diags:#?}"
    );
}

#[test]
fn without_a_lock_every_reader_but_the_allowed_ones_is_reported() {
    let pyproject = (CONTRACTS.replace("guarded-by = \"pkg.cache.Cache._lock\"\n", ""))
        .replace("guarded-by = \"pkg.state._LOCK\"\n", "");
    let p = project("guarded_by_reads_plain", &pyproject);
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    let in_file = |file: &str| {
        let found = found(&diags).into_iter();
        found.filter(|(_, path, _, _)| path == file).count()
    };
    assert_eq!(
        (in_file("pkg/cache.py"), in_file("pkg/names.py")),
        (10, 3),
        "{diags:#?}"
    );
}

#[test]
fn a_read_lock_naming_nothing_is_an_entry_that_matches_nothing() {
    let pyproject = CONTRACTS.replace("Cache._lock\"", "Cache._gone\"");
    let p = project("guarded_by_reads_unmatched", &pyproject);
    let (_, stdout, stderr) = p.check(&["--select", "MUT203"]);
    let warning = (stderr.lines())
        .find(|l| l.contains("`guarded-by` entry"))
        .unwrap_or_default();
    assert_eq!(
        warning,
        "warning: `guarded-by` entry `pkg.cache.Cache._gone` of read-owners `cache` \
         (contract at pyproject.toml:4) names no attribute, method, or `__dict__` key of \
         `pkg.cache.Cache` in the analyzed files; `pkg.cache.Cache._cond`, \
         `pkg.cache.Cache._count` or `pkg.cache.Cache._other` exist",
        "{stdout}{stderr}"
    );
}

#[test]
fn a_malformed_target_of_a_table_with_a_lock_is_a_configuration_error() {
    let pyproject = CONTRACTS.replace("\"pkg.cache.Cache._entries\"", "\"pkg.cache.Cache.[x\"");
    let p = project("guarded_by_reads_bad_target", &pyproject);
    let (code, stdout, stderr) = p.check(&["--select", "MUT203"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("invalid glob `[x` in read-owners.targets"),
        "{stderr}"
    );
}

#[test]
fn a_read_lock_that_is_no_attribute_or_module_name_is_a_configuration_error() {
    let pyproject = CONTRACTS.replace("\"pkg.state._LOCK\"", "\"_LOCK\"");
    let p = project("guarded_by_reads_invalid", &pyproject);
    let (code, stdout, stderr) = p.check(&["--select", "MUT203"]);
    assert_eq!(code, 2, "{stdout}{stderr}");
    assert!(
        stderr.contains("invalid read-owners `registry` guarded-by `_LOCK`"),
        "{stderr}"
    );
}

#[test]
fn a_lock_named_as_its_condition_is_held_under_the_lock_and_under_the_condition() {
    // `Cache._cond` is made on `Cache._lock`: holding either holds the condition's lock.
    let pyproject = CONTRACTS.replace("\"pkg.cache.Cache._lock\"", "\"pkg.cache.Cache._cond\"");
    let p = project("guarded_by_reads_condition", &pyproject);
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    let in_cache: Vec<u64> = (found(&diags).into_iter())
        .filter(|(_, path, _, _)| path == "pkg/cache.py")
        .map(|(_, _, line, _)| line)
        .collect();
    assert_eq!(in_cache, [18, 52, 56, 60, 68], "{diags:#?}");
}

const FRAMES: &str = r#"import sys

from pkg import state


def locked() -> object:
    with state._LOCK:
        frame = sys._getframe
    return frame


def unlocked() -> object:
    frame = sys._getframe
    return frame
"#;

#[test]
fn a_symbol_outside_the_project_read_holding_a_module_lock_is_allowed() {
    let pyproject = "[project]\nname = \"pkg\"\n\n[[tool.heki.read-owners]]\nname = \"frames\"\n\
                     targets = [\"<external>._*\"]\nguarded-by = \"pkg.state._LOCK\"\n";
    let p = Project::new("guarded_by_reads_external");
    p.write("pyproject.toml", pyproject)
        .write("pkg/__init__.py", "")
        .write("pkg/state.py", STATE)
        .write("pkg/frames.py", FRAMES);
    let diags = diagnostics(&p, &["--select", "MUT203"]);
    assert_eq!(
        found(&diags),
        [d("MUT203", "pkg/frames.py", 13, "unlocked")],
        "{diags:#?}"
    );
}

/// Reads of an object under its own lock, and under the lock of another object.
const OWN_LOCK: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.data: list[int] = []


class App:
    def __init__(self, cache: Cache) -> None:
        self.cache = cache

    def count(self) -> int:
        with self.cache.lock:
            return len(self.cache.data)


def parameter(cache: Cache) -> int:
    with cache.lock:
        return len(cache.data)


def loop(caches: list[Cache]) -> int:
    total = 0
    for cache in caches:
        with cache.lock:
            total += len(cache.data)
    return total


def another(a: Cache, b: Cache) -> int:
    with b.lock:
        return len(a.data)


def rebound(cache: Cache, other: Cache) -> int:
    with cache.lock:
        cache = other
        return len(cache.data)


def _count(cache: Cache) -> int:
    return len(cache.data)


def _count_twice(first: int, cache: Cache) -> int:
    return first + _count(cache)


def helped(cache: Cache) -> int:
    with cache.lock:
        return _count(cache) + _count_twice(1, cache)


def helped_by_another(cache: Cache, other: Cache) -> int:
    with other.lock:
        return _count_twice(1, cache)
"#;

#[test]
fn the_lock_of_the_object_read_guards_it() {
    let p = Project::new("ro_guard_own");
    p.write(
        "pyproject.toml",
        r#"[project]
name = "pkg"

[[tool.heki.read-owners]]
name = "data"
targets = ["pkg.cache.Cache.data"]
guarded-by = "pkg.cache.Cache.lock"
"#,
    )
    .write("pkg/__init__.py", "")
    .write("pkg/cache.py", OWN_LOCK);
    assert_eq!(
        found(&diagnostics(&p, &["--select", "MUT203"])),
        [
            d("MUT203", "pkg/cache.py", 34, "another"),
            d("MUT203", "pkg/cache.py", 40, "rebound"),
            d("MUT203", "pkg/cache.py", 58, "helped_by_another"),
        ]
    );
}
