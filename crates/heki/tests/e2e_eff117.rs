//! `EFF117` (`unlocked-write-of-guarded-state`) end to end: shared state a writer changes holding
//! a thread lock, changed elsewhere holding none, where a thread heki resolves runs one of the
//! writes. The harm shapes (a lost reset, a read-modify-write, a lost invalidation, a counter),
//! the thread entries, and the shapes that are not reported: a helper taking the lock (released
//! by the caller, or returning holding it), a nested scope under the lock, a caller holding it,
//! a mutator name on an object that is no container, construction, `threading.local`, an
//! after-fork handler, test code, code no thread runs; and the selection.

mod common;

use common::Project;
use serde_json::Value;

fn diagnostics(p: &Project, args: &[&str]) -> Vec<Value> {
    let mut all = vec!["--output-format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = p.check(&all);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    serde_json::from_str(&stdout).unwrap()
}

/// `(path, line, qualname, target)` of every `EFF117` diagnostic, sorted.
fn found(diags: &[Value]) -> Vec<(String, u64, String, String)> {
    let mut out: Vec<_> = diags
        .iter()
        .filter(|d| d["rule_code"] == "EFF117")
        .map(|d| {
            (
                d["path"].as_str().unwrap().to_owned(),
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
                d["target"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

fn d(path: &str, line: u64, qualname: &str, target: &str) -> (String, u64, String, String) {
    (path.into(), line, qualname.into(), target.into())
}

const SELECT: &[&str] = &["--select", "EFF117"];

/// A reader thread counting under the lock: a reset without it (a lost reset), a failure count
/// read and written back without it while the thread pops it under the lock.
const STATS: &str = r#"import threading


class Stats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.received = 0
        self.failures: dict[str, int] = {}
        self._load()

    def _load(self) -> None:
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        with self._lock:
            self.received += 1
            self.failures.pop("serial", None)

    def reset(self) -> None:
        self.received = 0

    def record(self, channel: str) -> None:
        self.failures[channel] = self.failures.get(channel, 0) + 1
"#;

/// A catalog rebuilt under a module lock on a worker thread, invalidated without the lock.
const CATALOG: &str = r#"import asyncio
import threading

_cat_lock = threading.Lock()
_cat: dict[str, float] = {"mtime": 0.0}
_version = 0


def _rebuild() -> None:
    global _version
    with _cat_lock:
        _cat["mtime"] = 1.0
        _version += 1


async def refresh() -> None:
    await asyncio.to_thread(_rebuild)


def exclude(name: str) -> None:
    global _version
    _cat["mtime"] = 0
    _version = 0


def _grab() -> None:
    _cat_lock.acquire()


def _drop() -> None:
    _cat_lock.release()


def invalidate_locked() -> None:
    _grab()
    _cat["mtime"] = 0
    _drop()
"#;

/// A `threading.Thread` subclass counting bytes without the lock a reset holds, and a module
/// list a thread pool's task appends to without the lock.
const SERIAL: &str = r#"import threading
from concurrent.futures import ThreadPoolExecutor


class Reader(threading.Thread):
    def __init__(self) -> None:
        super().__init__()
        self.stats_lock = threading.Lock()
        self.rx_bytes = 0

    def run(self) -> None:
        while True:
            data = b"x"
            self.rx_bytes += len(data)

    def reset_stats(self) -> None:
        with self.stats_lock:
            self.rx_bytes = 0


_seen_lock = threading.Lock()
_seen: list[str] = []


def add(line: str) -> None:
    with _seen_lock:
        _seen.append(line)


def _job(line: str) -> None:
    _seen.append(line)


def submit_all(pool: ThreadPoolExecutor, lines: list[str]) -> None:
    for line in lines:
        pool.submit(_job, line)
"#;

#[test]
fn reports_the_harm_shapes_with_the_locked_write() {
    let p = Project::new("eff117_harm");
    p.write("pkg/__init__.py", "")
        .write("pkg/stats.py", STATS)
        .write("pkg/catalog.py", CATALOG)
        .write("pkg/serial.py", SERIAL);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/catalog.py",
                22,
                "exclude",
                "pkg.catalog._cat->pkg.catalog._cat_lock"
            ),
            d(
                "pkg/catalog.py",
                23,
                "exclude",
                "pkg.catalog._version->pkg.catalog._cat_lock"
            ),
            d(
                "pkg/serial.py",
                14,
                "Reader.run",
                "self.rx_bytes->self.stats_lock"
            ),
            d(
                "pkg/serial.py",
                31,
                "_job",
                "pkg.serial._seen->pkg.serial._seen_lock"
            ),
            d(
                "pkg/stats.py",
                23,
                "Stats.reset",
                "self.received->self._lock"
            ),
            d(
                "pkg/stats.py",
                26,
                "Stats.record",
                "self.failures->self._lock"
            ),
        ]
    );
    let reset = diags
        .iter()
        .find(|d| d["qualname"] == "Stats.reset")
        .unwrap();
    assert_eq!(
        reset["message"],
        "`Stats.reset` assigns `self.received` where heki finds no lock held, while \
         `Stats._read` assigns it holding `self._lock`; `Stats._read` can run on another \
         thread, so the two writes can interleave and one can lose the other's update"
    );
    assert_eq!(reset["related"][0]["line"], 19);
    assert_eq!(
        reset["related"][0]["message"],
        "`Stats._read` assigns `self.received` here holding `self._lock`"
    );
    assert_eq!(reset["certainty"], "heuristic");
    let job = diags.iter().find(|d| d["qualname"] == "_job").unwrap();
    assert!(
        job["message"]
            .as_str()
            .unwrap()
            .contains("`_job` can run on another thread"),
        "{job:#?}"
    );
}

/// The shapes whose writes hold a lock, run while the object is built, or are not shared.
const HELD: &str = r#"import os
import threading


class Meter:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._mem = Client()
        self.calls = 0
        self.seen: set[str] = set()
        with self._lock:
            self.pending: list[int] = []
        os.register_at_fork(after_in_child=self._after_fork)

    def start(self) -> None:
        threading.Thread(target=self._loop).start()
        list(filter(self._ok, ["a"]))

    def _ok(self, key: str) -> bool:
        return bool(key)

    def _loop(self) -> None:
        with self._lock:
            self.calls += 1
            self.seen.add("x")
            self._mem = Client()
            if self._lock.locked():
                self.seen.discard("y")

    def _acquire_state(self, wait: float | None) -> bool:
        if wait is None:
            return self._lock.acquire()
        return self._lock.acquire(timeout=wait)

    def local_lock(self) -> None:
        with threading.Lock():
            self.calls = 3

    @staticmethod
    def touch(m: "Meter") -> None:
        m.calls = 1

    def _take(self) -> None:
        self._lock.acquire()

    def _give(self) -> None:
        self._lock.release()

    def flush(self) -> None:
        if not self._acquire_state(1.0):
            return
        try:
            self.calls = 0
            self._take_batch_locked()
        finally:
            self._lock.release()

    def _take_batch_locked(self) -> None:
        self.calls = 0

    def swap(self) -> None:
        self._take()
        self.calls = 2
        self._give()

    def rerun(self) -> None:
        with self._lock:
            any(self._request_locked() for _ in range(2))
            any(self.seen.add(k) for k in ["b"])
            list(map(lambda k: self._mark(k), ["a"]))

    def _request_locked(self) -> bool:
        self.calls += 1
        return True

    def _mark(self, key: str) -> None:
        self.seen.add(key)

    def remember(self, text: str) -> None:
        self._mem.add(text)

    def pend(self) -> None:
        self.pending.clear()

    def _after_fork(self) -> None:
        self.calls = 0


class Client:
    def add(self, text: str) -> None:
        print(text)


class PerThread(threading.local):
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.depth = 0

    def enter(self) -> None:
        with self.lock:
            self.depth += 1

    def leave(self) -> None:
        self.depth -= 1


_tls = threading.local()
_tls_lock = threading.Lock()


def _worker() -> None:
    with _tls_lock:
        _tls.value = 1
    holder = PerThread()
    holder.enter()


def clear() -> None:
    _tls.value = 0


def poke(m: Meter) -> None:
    m._take()
    m.calls = 5
    m._give()


def run_all(m: Meter) -> None:
    lock = threading.Lock()

    def work() -> None:
        with lock:
            m.calls = 1

    threading.Thread(target=work).start()


def start() -> None:
    threading.Thread(target=_worker).start()
"#;

/// Locked and unlocked writes no thread heki resolves runs, and a test writing locked state.
const NO_THREAD: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.items: dict[str, int] = {}

    def put(self, key: str) -> None:
        with self._lock:
            self.items[key] = 1

    def drop(self) -> None:
        self.items.clear()
"#;

const TEST: &str = r#"from pkg.stats import Stats


class FakeStats(Stats):
    def poke(self) -> None:
        self.received = 9
"#;

#[test]
fn leaves_held_setup_unshared_and_unthreaded_writes() {
    let p = Project::new("eff117_held");
    p.write("pkg/__init__.py", "")
        .write("pkg/meter.py", HELD)
        .write("pkg/cache.py", NO_THREAD)
        .write("pkg/stats.py", STATS)
        .write("tests/test_stats.py", TEST);
    let diags = diagnostics(&p, SELECT);
    // `remember` calls `add` on a client; `pend` empties a list guarded only in `__init__`,
    // a constructor's lock making nothing guarded.
    let shown: Vec<_> = found(&diags)
        .into_iter()
        .filter(|(path, ..)| path != "pkg/stats.py")
        .collect();
    assert_eq!(shown, vec![], "{diags:#?}");
}

#[test]
fn runs_only_when_selected_not_with_heuristic_alone() {
    let p = Project::new("eff117_selection");
    p.write("pkg/__init__.py", "").write("pkg/stats.py", STATS);
    // `check` passes `--heuristic`: that alone runs no rule.
    assert_eq!(found(&diagnostics(&p, &[])), vec![]);
    assert_eq!(
        found(&diagnostics(&p, &["--extend-select", "EFF117"])).len(),
        2
    );
    let plain = Project::new("eff117_no_locks");
    plain.write("m.py", "def f(xs: list[int]) -> None:\n    xs.append(1)\n");
    assert_eq!(found(&diagnostics(&plain, SELECT)), vec![]);
    let (code, stdout, _) = p.heki(&["rule", "EFF117", "--full"]);
    assert_eq!(code, 0);
    assert!(stdout.contains("## What a report states"), "{stdout}");
    assert!(stdout.contains("This rule is heuristic"), "{stdout}");
}

/// A class lock taken through `cls`, a declared global deleted, a lock released later that is not
/// the one held, a branch that never ends, and a helper taking a lock of another object.
const SHAPES: &str = r#"import threading


_reg_lock = threading.Lock()


class Registry:
    count = 0

    @classmethod
    def bump(cls) -> None:
        with _reg_lock:
            cls.count += 1

    @classmethod
    def reset(cls) -> None:
        cls.count = 0


_slot_lock = threading.Lock()
_slot = 0


def _fill() -> None:
    global _slot
    with _slot_lock:
        _slot = 1


def drop() -> None:
    global _slot
    del _slot


class Pair:
    def __init__(self) -> None:
        self._a = threading.Lock()
        self._b = threading.Lock()
        self.n = 0
        self.m = 0

    def start(self) -> None:
        threading.Thread(target=self._loop).start()
        threading.Thread(target=self._spin).start()

    def _loop(self) -> None:
        with self._a:
            self.n += 1
        self._b.release()

    def clear(self) -> None:
        self.n = 0

    def _spin(self) -> None:
        if self.m:
            while True:
                pass
        self._a.acquire()
        self.m += 1
        self._a.release()

    def zero(self) -> None:
        self.m = 0

    def _take(self) -> None:
        self._a.acquire()

    def _give(self) -> None:
        self._a.release()

    def merge(self, other: "Pair") -> None:
        other._take()
        self.m = 3
        other._give()


def borrow(one: Pair, other: Pair) -> None:
    other._take()
    other.n = 2
    other._give()


def run() -> None:
    threading.Thread(target=_fill).start()
    threading.Thread(target=Registry.bump).start()
"#;

#[test]
fn reports_writes_in_the_remaining_lock_shapes() {
    let p = Project::new("eff117_shapes");
    p.write("pkg/__init__.py", "")
        .write("pkg/shapes.py", SHAPES);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/shapes.py",
                17,
                "Registry.reset",
                "pkg.shapes.Registry.count->pkg.shapes._reg_lock"
            ),
            d(
                "pkg/shapes.py",
                32,
                "drop",
                "pkg.shapes._slot->pkg.shapes._slot_lock"
            ),
            d("pkg/shapes.py", 52, "Pair.clear", "self.n->self._a"),
            d("pkg/shapes.py", 63, "Pair.zero", "self.m->self._a"),
        ],
        "{diags:#?}"
    );
}

/// The line of the first line of `source` that contains `needle`.
fn line_of(source: &str, needle: &str) -> u64 {
    let at = source.lines().position(|l| l.contains(needle));
    at.unwrap_or_else(|| panic!("{needle}")) as u64 + 1
}

/// Writes of one state that cannot lose each other's update: items of a dict under different
/// constant keys (literals, a module constant, an integer), and stores of one constant in one
/// place (an attribute, a key), also after a test of the state. An unknown key, a clear, a
/// rebind, an item of a list, a read-modify-write, other constants (`True` against `1`), a
/// delete, and a third writer storing another constant meet.
const KEYS_AND_CONSTANTS: &str = r#"import threading

RESTARTS = "restarts"
IDLE = "idle"


class Pool:
    def __init__(self):
        self.cv = threading.Condition()
        self.stats = {"expired": 0, "leases": 0}
        threading.Thread(target=self._reap).start()

    def _reap(self):
        self.stats["expired"] += 1
        self.stats[RESTARTS] += 1
        self.stats[2] = 0
        del self.stats["dead"]

    def lease(self):
        with self.cv:
            self.stats["leases"] += 1


class Counts:
    def __init__(self):
        self.cv = threading.Condition()
        self.stats = {}
        self.slots = [0, 0]
        threading.Thread(target=self._reap).start()

    def _reap(self):
        with self.cv:
            self.stats["leases"] += 1
            self.slots[0] = 1

    def bump(self, key):
        self.stats[key] += 1

    def drop(self):
        self.stats.clear()

    def reset(self):
        self.stats = {}

    def again(self):
        self.stats["leases"] = 0

    def other_slot(self):
        self.slots[1] = 1


class Executor:
    def __init__(self):
        self._lock = threading.Lock()
        self._stopped = False
        self.incomplete = False
        self.state = None
        self.marks = {}
        threading.Thread(target=self._run).start()

    def _run(self):
        with self._lock:
            self._stopped = True
            self.state = IDLE
            self.marks["seen"] = None
            if self.incomplete:
                return
            self.incomplete = True

    def close(self):
        self._stopped = True
        self.incomplete = True
        self.state = "idle"
        self.marks["seen"] = None


class Flags:
    def __init__(self):
        self._lock = threading.Lock()
        self._stopped = False
        self.count = 0
        self.level = 0
        self.marks = {}
        threading.Thread(target=self._run, args=("a",)).start()
        threading.Thread(target=self.reopen).start()

    def _run(self, key):
        with self._lock:
            self.count += 1
            self.level = 1
            self.marks[key] = True

    def reopen(self):
        with self._lock:
            self._stopped = False

    def stop(self):
        self._stopped = True

    def zero(self):
        self.count = 1

    def flag(self):
        self.level = True

    def forget(self):
        del self.level

    def mark(self, key):
        self.marks[key] = True
"#;

#[test]
fn writes_that_cannot_lose_an_update_are_not_reported() {
    let p = Project::new("eff117_keys_constants");
    p.write("pkg/__init__.py", "")
        .write("pkg/pool.py", KEYS_AND_CONSTANTS);
    let at = |needle: &str| line_of(KEYS_AND_CONSTANTS, needle);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/pool.py",
                at("self.stats[key] += 1"),
                "Counts.bump",
                "self.stats->self.cv"
            ),
            d(
                "pkg/pool.py",
                at("self.stats.clear()"),
                "Counts.drop",
                "self.stats->self.cv"
            ),
            d(
                "pkg/pool.py",
                at("def reset") + 1,
                "Counts.reset",
                "self.stats->self.cv"
            ),
            d(
                "pkg/pool.py",
                at("self.stats[\"leases\"] = 0"),
                "Counts.again",
                "self.stats->self.cv"
            ),
            d(
                "pkg/pool.py",
                at("self.slots[1] = 1"),
                "Counts.other_slot",
                "self.slots->self.cv"
            ),
            d(
                "pkg/pool.py",
                at("def stop") + 1,
                "Flags.stop",
                "self._stopped->self._lock"
            ),
            d(
                "pkg/pool.py",
                at("self.count = 1"),
                "Flags.zero",
                "self.count->self._lock"
            ),
            d(
                "pkg/pool.py",
                at("self.level = True"),
                "Flags.flag",
                "self.level->self._lock"
            ),
            d(
                "pkg/pool.py",
                at("def forget") + 1,
                "Flags.forget",
                "self.level->self._lock"
            ),
            d(
                "pkg/pool.py",
                at("def mark") + 1,
                "Flags.mark",
                "self.marks->self._lock"
            ),
        ],
        "{diags:#?}"
    );
}

/// A lock read with `getattr` and a constant name (a literal or a module constant), with or
/// without a `None` default, is the lock the attribute holds: a `with` over it holds it, and a
/// write holding it guards the state, which a `getattr` with a constant name also reads. A name
/// computed at run time, or a default that is no `None`, holds no lock heki sees.
const GETATTR_LOCKS: &str = r#"import contextlib
import threading

WORKER_LOCK = "_worker_lock"


class Host:
    def __init__(self):
        self._start_lock = threading.Lock()
        self._worker_lock = threading.Lock()
        self.threads = []

    def start(self):
        with self._start_lock:
            t = threading.Thread(target=self.ensure_worker)
            self.threads.append(t)
            t.start()

    def ensure_worker(self):
        lock = getattr(self, "_worker_lock", None)
        if lock is None:
            return
        with lock:
            self.threads.append(threading.current_thread())

    def ensure_named(self):
        with getattr(self, WORKER_LOCK):
            self.threads.append(None)

    def ensure_any(self, name):
        lock = getattr(self, name, None)
        if lock is None:
            return
        with lock:
            self.threads.append(name)

    def ensure_plain(self):
        with getattr(self, "_worker_lock", contextlib.nullcontext()):
            self.threads.append(0)

    def ensure_bound(self):
        lock = getattr(self, "_worker_lock", contextlib.nullcontext())
        with lock:
            self.threads.append(1)


class Filled:
    def __init__(self):
        self._lock = threading.Lock()
        self.items = []
        threading.Thread(target=self._fill).start()

    def _fill(self):
        with getattr(self, "_lock"):
            self.items.append(1)

    def clear(self):
        self.items.clear()

    def drop(self):
        getattr(self, "items", None).pop()

    def add_default(self):
        getattr(self, "items", []).append(2)
"#;

#[test]
fn a_lock_read_with_getattr_and_a_constant_name_is_held() {
    let p = Project::new("eff117_getattr_locks");
    p.write("pkg/__init__.py", "")
        .write("pkg/host.py", GETATTR_LOCKS);
    let at = |needle: &str| line_of(GETATTR_LOCKS, needle);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/host.py",
                at("self.threads.append(name)"),
                "Host.ensure_any",
                "self.threads->self._worker_lock"
            ),
            d(
                "pkg/host.py",
                at("self.threads.append(0)"),
                "Host.ensure_plain",
                "self.threads->self._worker_lock"
            ),
            d(
                "pkg/host.py",
                at("self.threads.append(1)"),
                "Host.ensure_bound",
                "self.threads->self._worker_lock"
            ),
            d(
                "pkg/host.py",
                at("self.items.clear()"),
                "Filled.clear",
                "self.items->self._lock"
            ),
            d(
                "pkg/host.py",
                at("getattr(self, \"items\", None).pop()"),
                "Filled.drop",
                "self.items->self._lock"
            ),
        ],
        "{diags:#?}"
    );
}

/// The builtin `getattr` reads the state the same way when the module `builtins` qualifies it
/// (under its own name or an `import ... as` name), an import renames it, or a name holds it.
const GETATTR_SPELLINGS: &str = r#"import builtins
import builtins as b
import threading
from builtins import getattr as get


class Spelled:
    def __init__(self):
        self._lock = threading.Lock()
        self.items = []
        threading.Thread(target=self._fill).start()

    def _fill(self):
        with self._lock:
            self.items.append(1)

    def qualified(self):
        builtins.getattr(self, "items").clear()

    def qualified_as(self):
        b.getattr(self, "items", None).pop()

    def renamed(self):
        get(self, "items").clear()

    def held(self):
        read = getattr
        read(self, "items").clear()
"#;

#[test]
fn a_getattr_qualified_renamed_or_held_in_a_name_reads_the_state() {
    let p = Project::new("eff117_getattr_spellings");
    p.write("pkg/__init__.py", "")
        .write("pkg/spelled.py", GETATTR_SPELLINGS);
    let at = |needle: &str| line_of(GETATTR_SPELLINGS, needle);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/spelled.py",
                at("builtins.getattr(self, \"items\").clear()"),
                "Spelled.qualified",
                "self.items->self._lock"
            ),
            d(
                "pkg/spelled.py",
                at("b.getattr(self, \"items\", None).pop()"),
                "Spelled.qualified_as",
                "self.items->self._lock"
            ),
            d(
                "pkg/spelled.py",
                at("get(self, \"items\").clear()"),
                "Spelled.renamed",
                "self.items->self._lock"
            ),
            d(
                "pkg/spelled.py",
                at("read(self, \"items\").clear()"),
                "Spelled.held",
                "self.items->self._lock"
            ),
        ],
        "{diags:#?}"
    );
}

/// The classes of one module: a guarding writer in a coroutine function a thread only creates, a
/// target a constructor also calls, a lock written in two branches of one function.
const THREAD_ENTRIES: &str = r#"import threading


class Coroutine:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.n = 0

    def start(self) -> None:
        threading.Thread(target=self._run).start()

    async def _run(self) -> None:
        with self._lock:
            self.n += 1

    def reset(self) -> None:
        self.n = 0


class Rebuilt:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.count = 0
        self._reset()
        threading.Thread(target=self._reset).start()

    def _reset(self) -> None:
        self.count = 0

    def bump(self) -> None:
        with self._lock:
            self.count += 1


class Branches:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.n = 0

    def start(self) -> None:
        threading.Thread(target=self._loop).start()

    def _loop(self) -> None:
        if self.n:
            with self._lock:
                self.n += 1
        else:
            self.n = 0
"#;

#[test]
fn counts_only_a_thread_running_the_body_and_a_writer_other_than_the_reported_one() {
    let p = Project::new("eff117_entries");
    p.write("pkg/__init__.py", "")
        .write("pkg/entries.py", THREAD_ENTRIES);
    let diags = diagnostics(&p, SELECT);
    let reset = line_of(THREAD_ENTRIES, "def _reset") + 1;
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/entries.py",
            reset,
            "Rebuilt._reset",
            "self.count->self._lock"
        )],
        "{diags:#?}"
    );
}

/// A test package whose `__init__.py` guards a global, a project module writing it unlocked.
#[test]
fn a_guarding_writer_in_a_test_package_init_guards_nothing() {
    let p = Project::new("eff117_test_init");
    let init = "import threading\n\n_lock = threading.Lock()\ncounter = 0\n\n\n\
                def increment() -> None:\n    global counter\n    with _lock:\n        counter += 1\n\n\n\
                def start() -> None:\n    threading.Thread(target=increment).start()\n";
    p.write("pkg/__init__.py", "")
        .write("tests/__init__.py", init)
        .write(
            "pkg/app.py",
            "import tests\n\n\ndef reset() -> None:\n    tests.counter = 0\n",
        );
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![]);
    // The same writer outside a test directory does guard it.
    let q = Project::new("eff117_plain_init");
    q.write("pkg/__init__.py", "")
        .write("libs/__init__.py", init)
        .write(
            "pkg/app.py",
            "import libs\n\n\ndef reset() -> None:\n    libs.counter = 0\n",
        );
    assert_eq!(
        found(&diagnostics(&q, SELECT)),
        vec![d("pkg/app.py", 5, "reset", "libs.counter->libs._lock")]
    );
}

/// A function every call of which holds the lock, that gives it back before it writes, and one
/// that gives it back after.
const ENTRY_RELEASED: &str = r#"import threading

_lock = threading.Lock()
count = 0


def _worker() -> None:
    global count
    with _lock:
        count += 1


def start() -> None:
    threading.Thread(target=_worker).start()


def _reset_after_release() -> None:
    global count
    _lock.release()
    count = 0


def _reset_before_release() -> None:
    global count
    count = 0
    _lock.release()


def reset_after() -> None:
    _lock.acquire()
    _reset_after_release()


def reset_before() -> None:
    _lock.acquire()
    _reset_before_release()
"#;

#[test]
fn a_lock_given_back_before_the_write_does_not_cover_it() {
    let p = Project::new("eff117_entry_released");
    p.write("pkg/__init__.py", "")
        .write("pkg/gate.py", ENTRY_RELEASED);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/gate.py",
            line_of(ENTRY_RELEASED, "    count = 0"),
            "_reset_after_release",
            "pkg.gate.count->pkg.gate._lock"
        )],
        "{diags:#?}"
    );
}

/// A lock a worker thread takes and a call whose targets disagree about taking one.
const CALLS_HOLDING: &str = r#"import asyncio
import threading

_lock = threading.Lock()
count = 0
total = 0


def _bump() -> None:
    global count, total
    with _lock:
        count += 1
        total += 1


def start() -> None:
    threading.Thread(target=_bump).start()


def _acquire() -> None:
    _lock.acquire()


async def offload() -> None:
    global count
    await asyncio.to_thread(_acquire)
    count = 0


class Gate:
    def enter(self) -> None:
        _lock.acquire()


class NoGate(Gate):
    def enter(self) -> None:
        pass


def use(gate: Gate) -> None:
    global total
    gate.enter()
    total = 0
"#;

#[test]
fn a_call_holds_a_lock_for_its_caller_only_when_the_caller_takes_it_in_every_target() {
    let p = Project::new("eff117_calls_holding");
    p.write("pkg/__init__.py", "")
        .write("pkg/calls.py", CALLS_HOLDING);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/calls.py",
                line_of(CALLS_HOLDING, "    count = 0"),
                "offload",
                "pkg.calls.count->pkg.calls._lock"
            ),
            d(
                "pkg/calls.py",
                line_of(CALLS_HOLDING, "    total = 0"),
                "use",
                "pkg.calls.total->pkg.calls._lock"
            ),
        ],
        "{diags:#?}"
    );
}

/// A global dict guarded in one module, cleared in another through an import under another name.
#[test]
fn a_global_imported_under_another_name_is_the_guarded_state() {
    let p = Project::new("eff117_alias");
    let state = "import threading\n\nLOCK = threading.Lock()\nCACHE: dict[str, int] = {}\n\n\n\
                 def fill() -> None:\n    with LOCK:\n        CACHE[\"a\"] = 1\n\n\n\
                 def start() -> None:\n    threading.Thread(target=fill).start()\n";
    p.write("pkg/__init__.py", "")
        .write("pkg/state.py", state)
        .write(
            "pkg/other.py",
            "from pkg.state import CACHE as entries\n\n\ndef drop() -> None:\n    entries.clear()\n",
        );
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        vec![d(
            "pkg/other.py",
            5,
            "drop",
            "pkg.state.CACHE->pkg.state.LOCK"
        )]
    );
}

/// What each executor runs the callable on: a process pool in another process, the default
/// executor and a thread pool on a thread.
const EXECUTORS: &str = r#"import asyncio
import threading
from concurrent.futures import ProcessPoolExecutor, ThreadPoolExecutor

_lock = threading.Lock()
process = 0
default = 0
pool = 0


def _process_job() -> None:
    global process
    with _lock:
        process += 1


def _default_job() -> None:
    global default
    with _lock:
        default += 1


def _pool_job() -> None:
    global pool
    with _lock:
        pool += 1


async def go() -> None:
    loop = asyncio.get_running_loop()
    workers = ProcessPoolExecutor()
    await loop.run_in_executor(workers, _process_job)
    await loop.run_in_executor(None, _default_job)
    await loop.run_in_executor(ThreadPoolExecutor(), _pool_job)


def reset() -> None:
    global process, default, pool
    process = 0
    default = 0
    pool = 0
"#;

#[test]
fn a_process_pool_runs_no_thread_entry() {
    let p = Project::new("eff117_executors");
    p.write("pkg/__init__.py", "")
        .write("pkg/exec.py", EXECUTORS);
    let diags = diagnostics(&p, SELECT);
    let reported: Vec<_> = found(&diags).into_iter().map(|f| f.3).collect();
    assert_eq!(
        reported,
        vec![
            "pkg.exec.default->pkg.exec._lock".to_owned(),
            "pkg.exec.pool->pkg.exec._lock".to_owned()
        ],
        "{diags:#?}"
    );
}

/// Functions handed to a process (a `multiprocessing.Process` target, a process pool's `submit`,
/// `map` and `run_in_executor`), a helper only one of them calls, and one also called here, beside
/// a thread writing the same state holding the lock. A child writes holding it beside a thread
/// writing without it.
const CHILDREN: &str = r#"import asyncio
import multiprocessing
import os
import threading
from concurrent.futures import ProcessPoolExecutor

_lock = threading.Lock()
count = 0


def child() -> None:
    os.environ["MODE"] = "child"


def pooled() -> None:
    os.chdir("/tmp")


def counted(_: int) -> None:
    global count
    count = 0


def helper() -> None:
    os.environ["MODE"] = "helper"


def child_with_helper() -> None:
    helper()


def executed() -> None:
    global count
    count = 1


def both() -> None:
    os.environ["MODE"] = "both"


def worker() -> None:
    global count
    with _lock:
        os.environ["MODE"] = "worker"
        os.chdir("/")
        count += 1


def guarded_child() -> None:
    with _lock:
        os.umask(0o22)


def unlocked_thread() -> None:
    os.umask(0o77)


async def main() -> None:
    threading.Thread(target=worker).start()
    threading.Thread(target=unlocked_thread).start()
    multiprocessing.Process(target=child).start()
    multiprocessing.Process(None, child_with_helper).start()
    multiprocessing.Process(target=both).start()
    multiprocessing.Process(target=guarded_child).start()
    pool = ProcessPoolExecutor()
    pool.submit(pooled)
    pool.map(counted, [1])
    await asyncio.get_running_loop().run_in_executor(pool, executed)
    both()
"#;

#[test]
fn a_function_handed_to_a_process_meets_no_write_of_the_parent() {
    let p = Project::new("eff117_children");
    p.write("pkg/__init__.py", "")
        .write("pkg/children.py", CHILDREN);
    let diags = diagnostics(&p, SELECT);
    let line = line_of(CHILDREN, r#"os.environ["MODE"] = "both""#);
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/children.py",
            line,
            "both",
            "os.environ->pkg.children._lock"
        )],
        "{diags:#?}"
    );
}

/// Constructors and a helper only a constructor calls, writing what a thread they start clears
/// holding the lock: after their own start, after a call of a method starting it, before the
/// start, and on a branch the start is not on.
const BUILT: &str = r#"import threading


class Cache:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._t = threading.Thread(target=self._expire_loop, daemon=True)
        self._t.start()
        self.items["cache"] = 1

    def _expire_loop(self) -> None:
        with self.lock:
            self.items.clear()


class Started:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._start()
        self.items["started"] = 1

    def _start(self) -> None:
        threading.Thread(target=self._loop, daemon=True).start()

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Before:
    def __init__(self, run: bool) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self.items["before"] = 1
        if run:
            threading.Thread(target=self._loop, daemon=True).start()
        else:
            self.items["branch"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Helper:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._setup()

    def _setup(self) -> None:
        threading.Thread(target=self._loop, daemon=True).start()
        self.items["helper"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()
"#;

#[test]
fn a_write_while_an_object_is_built_after_it_starts_a_thread_is_shared() {
    let p = Project::new("eff117_built_after_start");
    p.write("pkg/__init__.py", "").write("pkg/built.py", BUILT);
    let diags = diagnostics(&p, SELECT);
    let reported: Vec<(u64, String)> = (found(&diags).into_iter()).map(|f| (f.1, f.2)).collect();
    let at = |key: &str| line_of(BUILT, &format!(r#"self.items["{key}"] = 1"#));
    assert_eq!(
        reported,
        vec![
            (at("cache"), "Cache.__init__".to_owned()),
            (at("started"), "Started.__init__".to_owned()),
            (at("helper"), "Helper._setup".to_owned()),
        ],
        "{diags:#?}"
    );
}

/// Thread objects made while an object is built, each writer beside a thread writing the same
/// state holding the lock. Making a `threading.Thread` starts nothing: `Worker` only makes its
/// thread and `start` starts it later, `Local` and `Kept` write before and after the start of
/// the thread they made, `Ordered` calls a helper on `self` before and one after its start,
/// `Deferred` starts its thread in a helper on `self`, `Handed` and `HandedOut` hand the thread
/// object they made to a helper starting it (a method writing after the start, a function
/// called with a copy by keyword), `Registered` hands its object to a helper and starts it
/// itself, `Service` builds a `Worker` in its base class's constructor, `Pumped` starts a
/// `threading.Thread` subclass, and `launch` keeps its thread in a global.
const MADE: &str = r#"import threading

_lock = threading.Lock()
_worker = None
count = 0


def _run() -> None:
    global count
    with _lock:
        count += 1


def launch() -> None:
    global _worker, count
    _worker = threading.Thread(target=_run, daemon=True)
    count = 0
    _worker.start()
    count = 1


class Worker:
    def __init__(self) -> None:
        self.thread = threading.Thread(target=self._loop, daemon=True)
        self._lock = threading.Lock()
        self._started = False

    def start(self) -> None:
        with self._lock:
            if not self._started:
                self._started = True
                self.thread.start()

    def _loop(self) -> None:
        pass


class Local:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        t = threading.Thread(target=self._loop, daemon=True)
        self.items["made"] = 1
        t.start()
        self.items["local"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Kept:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._t = threading.Thread(target=self._loop, daemon=True)
        self.items["kept"] = 1
        self._t.start()
        self.items["started"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Ordered:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._t = threading.Thread(target=self._loop, daemon=True)
        self._prepare()
        self._t.start()
        self._refresh()

    def _prepare(self) -> None:
        self.items["prepared"] = 1

    def _refresh(self) -> None:
        self.items["refreshed"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Deferred:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._t = threading.Thread(target=self._loop, daemon=True)
        self.items["deferred"] = 1
        self._begin()
        self.items["begun"] = 1

    def _begin(self) -> None:
        self._t.start()

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


def _begin_thread(thread: threading.Thread) -> None:
    thread.start()


class Handed:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        t = threading.Thread(target=self._loop, daemon=True)
        self.items["handing"] = 1
        self._begin(t)
        self.items["handed"] = 1

    def _begin(self, t: threading.Thread) -> None:
        t.start()
        self.items["helper"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class HandedOut:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        t = threading.Thread(target=self._loop, daemon=True)
        u = t
        _begin_thread(thread=u)
        self.items["handed out"] = 1

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Registered:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        t = threading.Thread(target=self._loop, daemon=True)
        self._track(t)
        self.items["tracked"] = 1
        t.start()
        self.items["registered"] = 1

    def _track(self, t: threading.Thread) -> None:
        self.threads = [t]

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Base:
    def __init__(self) -> None:
        self.worker = Worker()


class Service(Base):
    def __init__(self) -> None:
        super().__init__()
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self.items["service"] = 1

    def run(self) -> None:
        threading.Thread(target=self._loop, daemon=True).start()

    def _loop(self) -> None:
        with self.lock:
            self.items.clear()


class Pump(threading.Thread):
    def __init__(self, owner: "Pumped") -> None:
        super().__init__(daemon=True)
        self.owner = owner

    def run(self) -> None:
        self.owner.drain()


class Pumped:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.items: dict[str, int] = {}
        self._pump = Pump(self)
        self._pump.start()
        self.items["pumped"] = 1

    def drain(self) -> None:
        with self.lock:
            self.items.clear()


def spawn() -> None:
    threading.Thread(target=lambda: Worker().start()).start()
    Service().run()
"#;

#[test]
fn making_a_thread_object_starts_no_thread() {
    let p = Project::new("eff117_made_threads");
    p.write("pkg/__init__.py", "").write("pkg/made.py", MADE);
    let diags = diagnostics(&p, SELECT);
    let reported: Vec<(u64, String)> = (found(&diags).into_iter()).map(|f| (f.1, f.2)).collect();
    let at = |key: &str| line_of(MADE, &format!(r#"self.items["{key}"] = 1"#));
    assert_eq!(
        reported,
        vec![
            (line_of(MADE, "    count = 1"), "launch".to_owned()),
            (at("local"), "Local.__init__".to_owned()),
            (at("started"), "Kept.__init__".to_owned()),
            (at("refreshed"), "Ordered._refresh".to_owned()),
            (at("begun"), "Deferred.__init__".to_owned()),
            (at("handed"), "Handed.__init__".to_owned()),
            (at("helper"), "Handed._begin".to_owned()),
            (at("handed out"), "HandedOut.__init__".to_owned()),
            (at("registered"), "Registered.__init__".to_owned()),
        ],
        "{diags:#?}"
    );
}

/// Two claims whose heartbeat thread runs the subclass's `command`, writing `held` holding its
/// lock: `LockedClaim` replaces `release` without calling it, `SuperLease` calls it through
/// `super()`.
const CLAIMS: &str = r#"import threading


class Claim:
    def __init__(self) -> None:
        self.held = False

    def start(self) -> None:
        def renew() -> None:
            self.command()

        threading.Thread(target=renew, daemon=True).start()

    def command(self) -> int:
        return 0

    def release(self) -> None:
        self.held = False


class LockedClaim(Claim):
    def __init__(self) -> None:
        super().__init__()
        self._lock = threading.Lock()

    def command(self) -> int:
        with self._lock:
            self.held = True
        return 0

    def release(self) -> None:
        with self._lock:
            self.held = False


class Lease:
    def __init__(self) -> None:
        self.held = False

    def start(self) -> None:
        def renew() -> None:
            self.command()

        threading.Thread(target=renew, daemon=True).start()

    def command(self) -> int:
        return 0

    def release(self) -> None:
        self.held = False


class SuperLease(Lease):
    def __init__(self) -> None:
        super().__init__()
        self._lock = threading.Lock()

    def command(self) -> int:
        with self._lock:
            self.held = True
        return 0

    def release(self) -> None:
        super().release()
"#;

#[test]
fn a_base_method_a_subclass_replaces_meets_no_write_of_that_subclass() {
    let p = Project::new("eff117_replaced_methods");
    p.write("pkg/__init__.py", "")
        .write("pkg/claims.py", CLAIMS);
    let diags = diagnostics(&p, SELECT);
    let reported: Vec<(u64, String)> = (found(&diags).into_iter()).map(|f| (f.1, f.2)).collect();
    assert_eq!(
        reported,
        vec![(50, "Lease.release".to_owned())],
        "{diags:#?}"
    );
}

/// A lease whose heartbeat thread runs the subclass's `command`, writing `held` holding its
/// lock, and whose `release` the mixin `Pinned` replaces with `None` in one subclass.
const PINNED: &str = r#"import threading


class Lease:
    def __init__(self) -> None:
        self.held = False

    def start(self) -> None:
        def renew() -> None:
            self.command()

        threading.Thread(target=renew, daemon=True).start()

    def command(self) -> int:
        return 0

    def release(self) -> None:
        self.held = False


class Pinned:
    release = None


class Subclass(Pinned, Lease):
    def __init__(self) -> None:
        super().__init__()
        self._lock = threading.Lock()

    def command(self) -> int:
        with self._lock:
            self.held = True
        return 0
"#;

/// A class attribute earlier along the MRO replaces the base's `release`, which then runs on no
/// instance of the subclass. With no mixin or a conditional binding it can still run.
#[test]
fn a_base_method_a_class_attribute_replaces_meets_no_write_of_that_subclass() {
    let p = Project::new("eff117_value_replaced_methods");
    p.write("pkg/__init__.py", "")
        .write("pkg/pinned.py", PINNED)
        .write(
            "pkg/conditional.py",
            &PINNED.replace(
                "    release = None",
                "    if threading.active_count() > 1:\n        release = None",
            ),
        )
        .write(
            "pkg/locked.py",
            &PINNED.replace("class Subclass(Pinned, Lease)", "class Subclass(Lease)"),
        );
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![
            d(
                "pkg/conditional.py",
                18,
                "Lease.release",
                "self.held->self._lock"
            ),
            d(
                "pkg/locked.py",
                18,
                "Lease.release",
                "self.held->self._lock"
            ),
        ],
        "{diags:#?}"
    );
}

/// A base class whose methods write a timer, a subclass calling them holding its lock and
/// arming the timer again holding it on a timer thread, and a sibling subclass that has neither.
const TIMERS: &str = r#"import asyncio
import threading


class Base:
    def __init__(self) -> None:
        self._timer: threading.Timer | asyncio.TimerHandle | None = None

    def _clear_timer(self) -> None:
        if self._timer is not None:
            self._timer.cancel()
            self._timer = None

    def _clear_all(self) -> None:
        self._drop()

    def _drop(self) -> None:
        self._timer = None
"#;

const THREAD_GROUPER: &str = r#"import threading

from pkg.timers import Base


class ThreadGrouper(Base):
    def __init__(self) -> None:
        super().__init__()
        self._lock = threading.Lock()

    def update(self) -> None:
        with self._lock:
            self._clear_timer()
            self._clear_all()
            self._timer = threading.Timer(1.0, self._fired)
            self._timer.start()

    def _fired(self) -> None:
        with self._lock:
            self._timer = threading.Timer(1.0, self._fired)
            self._timer.start()
"#;

const LOOP_GROUPER: &str = r#"import asyncio

from pkg.timers import Base


class LoopGrouper(Base):
    async def update(self) -> None:
        self._clear_timer()
        self._clear_all()
        self._timer = asyncio.get_running_loop().call_later(1.0, self._clear_timer)
"#;

/// The `EFF117` reports of the timer project, with `edit` applied to its modules: the path,
/// the line, and the reported function with the line's text.
fn timer_reports(name: &str, edit: impl Fn(&str, &str) -> String) -> Vec<(String, u64, String)> {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "");
    let mut sources = Vec::new();
    for (path, source) in [
        ("pkg/timers.py", TIMERS),
        ("pkg/thread_grouper.py", THREAD_GROUPER),
        ("pkg/loop_grouper.py", LOOP_GROUPER),
    ] {
        let edited = edit(path, source);
        p.write(path, &edited);
        sources.push((path, edited));
    }
    let diags = diagnostics(&p, SELECT);
    found(&diags)
        .into_iter()
        .map(|(path, line, qualname, _)| {
            let source = &sources.iter().find(|(p, _)| *p == path).unwrap().1;
            let text = source.lines().nth(line as usize - 1).unwrap().trim();
            (path, line, format!("{qualname}: {text}"))
        })
        .collect()
}

/// The subclass's calls of the base methods without its lock.
const STOP_UNLOCKED: &str = "
    def stop(self) -> None:
        self._clear_timer()
        self._clear_all()
";

/// Calls of the base methods on a receiver other than `self`.
const FLUSH: &str = "

def flush(grouper: Base) -> None:
    grouper._clear_timer()
    grouper._clear_all()
";

/// A class deriving from both subclasses.
const BOTH: &str = "

class Both(LoopGrouper, ThreadGrouper):
    pass
";

/// A thread of the base class writing the timer holding a lock of the base's module.
const BASE_THREAD: &str = "
    def watch(self) -> None:
        threading.Thread(target=self._tick).start()

    def _tick(self) -> None:
        with _guard:
            self._timer = threading.Timer(1.0, self._tick)
";

#[test]
fn a_base_method_whose_calls_on_a_subclass_hold_its_lock_is_not_reported_for_a_sibling() {
    let line = |source: &str, text: &str| {
        let at = source.lines().position(|l| l == text);
        at.unwrap_or_else(|| panic!("{text}")) as u64 + 1
    };
    let writes = |source: &str| {
        vec![
            (
                "pkg/timers.py".to_owned(),
                line(source, "            self._timer = None"),
                "Base._clear_timer: self._timer = None".to_owned(),
            ),
            (
                "pkg/timers.py".to_owned(),
                line(source, "        self._timer = None"),
                "Base._drop: self._timer = None".to_owned(),
            ),
        ]
    };
    let only = |module: &'static str, change: fn(&str) -> String| {
        move |path: &str, source: &str| {
            if path == module {
                change(source)
            } else {
                source.to_owned()
            }
        }
    };
    // Every call that may run the base methods on a `ThreadGrouper` holds its lock, also the
    // call of the helper one call further down; the sibling's calls never run on one.
    assert_eq!(timer_reports("eff117_timers", |_, s| s.to_owned()), vec![]);
    // The subclass also calls them without the lock.
    let stop = only("pkg/thread_grouper.py", |s| format!("{s}{STOP_UNLOCKED}"));
    assert_eq!(timer_reports("eff117_timers_stop", stop), writes(TIMERS));
    // A call on a receiver other than `self` may run them on any instance.
    let flush = only("pkg/loop_grouper.py", |s| format!("{s}{FLUSH}"));
    assert_eq!(timer_reports("eff117_timers_flush", flush), writes(TIMERS));
    // A class deriving from both makes the sibling's calls run on a `ThreadGrouper` too.
    let both = only("pkg/loop_grouper.py", |s| {
        let import = "from pkg.thread_grouper import ThreadGrouper\nfrom pkg.timers import Base\n";
        format!("{s}{BOTH}").replace("from pkg.timers import Base\n", import)
    });
    assert_eq!(timer_reports("eff117_timers_both", both), writes(TIMERS));
    // The subclass never calls them: nothing shows how they run on its instances.
    let uncalled = only("pkg/thread_grouper.py", |s| {
        s.replace(
            "            self._clear_timer()\n            self._clear_all()\n",
            "",
        )
    });
    assert_eq!(
        timer_reports("eff117_timers_uncalled", uncalled),
        writes(TIMERS)
    );
    // A guarding write of the base class itself meets the writes on every instance, the
    // sibling's own write too.
    let base_guard = |s: &str| {
        let guarded = "import threading\n\n_guard = threading.Lock()\n";
        format!("{s}{BASE_THREAD}").replace("import threading\n", guarded)
    };
    let base_thread = only("pkg/timers.py", base_guard);
    let sibling = (
        "pkg/loop_grouper.py".to_owned(),
        line(LOOP_GROUPER, "        self._timer = asyncio.get_running_loop().call_later(1.0, self._clear_timer)"),
        "LoopGrouper.update: self._timer = asyncio.get_running_loop().call_later(1.0, self._clear_timer)".to_owned(),
    );
    let mut expected = vec![sibling];
    expected.extend(writes(&base_guard(TIMERS)));
    assert_eq!(
        timer_reports("eff117_timers_base_thread", base_thread),
        expected
    );
}

/// A base class whose methods change a list its body binds and bind a counter, a subclass
/// calling them holding its lock and writing both holding it on a thread, and a sibling subclass
/// calling them with no lock.
const SHARED_ITEMS: &str = r#"import threading


class Base:
    items: list[int] = []

    def clear(self) -> None:
        self.items.clear()

    def reset(self) -> None:
        self.count = 0


class ThreadGrouper(Base):
    def __init__(self) -> None:
        self._lock = threading.Lock()

    def update(self, x: int) -> None:
        with self._lock:
            self.clear()
            self.reset()
        threading.Thread(target=self._add, args=(x,)).start()

    def _add(self, x: int) -> None:
        with self._lock:
            self.items.append(x)
            self.count = x


class LoopGrouper(Base):
    def update(self) -> None:
        self.clear()
        self.reset()
"#;

#[test]
fn a_base_method_held_on_a_subclass_is_reported_for_a_change_of_a_container_siblings_share() {
    let p = Project::new("eff117_shared_items");
    p.write("m.py", SHARED_ITEMS);
    let line = |text: &str| {
        let at = SHARED_ITEMS.lines().position(|l| l.trim() == text);
        at.unwrap_or_else(|| panic!("{text}")) as u64 + 1
    };
    let clear = d(
        "m.py",
        line("self.items.clear()"),
        "Base.clear",
        "self.items->self._lock",
    );
    let reset = d(
        "m.py",
        line("self.count = 0"),
        "Base.reset",
        "self.count->self._lock",
    );
    // The sibling's `clear` changes the list the class body binds, which the subclass's thread
    // changes too. Binding the counter changes only the sibling's own attribute.
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![clear.clone()]);
    // The subclass overrides `clear`: its thread still changes the list the sibling clears.
    let overridden = SHARED_ITEMS.replace(
        "    def update(self, x: int) -> None:\n",
        "    def clear(self) -> None:\n        pass\n\n    def update(self, x: int) -> None:\n",
    );
    p.write("m.py", &overridden);
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![clear.clone()]);
    // The subclass never calls them: nothing shows how they run on its instances.
    let uncalled = SHARED_ITEMS.replace(
        "            self.clear()\n            self.reset()\n",
        "            pass\n",
    );
    p.write("m.py", &uncalled);
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![clear.clone(), reset]);
    // A call on another receiver, made holding a lock, may run them on any instance, the
    // subclass's too.
    p.write("m.py", &format!("{uncalled}{HELD_FLUSH}"));
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![clear]);
}

/// Calls of the base methods on a receiver other than `self`, holding a lock of the module.
const HELD_FLUSH: &str = "

_flush_lock = threading.Lock()


def flush(grouper: Base) -> None:
    with _flush_lock:
        grouper.clear()
        grouper.reset()
";

/// The methods of the start-order shapes, each in a class of its own whose `_refresh` assigns
/// `self.token` holding `self._lock` ([`start_order_module`]).
const START_ORDER: &[(&str, &str)] = &[
    (
        "Comprehension",
        r#"    def enrich(self, items):
        self.token = "first"
        workers = [threading.Thread(target=self._refresh) for _ in items]
        for w in workers:
            w.start()
        for w in workers:
            w.join()
"#,
    ),
    (
        "Pool",
        r#"    def enrich(self, items):
        self.token = None
        with ThreadPoolExecutor() as ex:
            for fut in [ex.submit(self._refresh) for _ in items]:
                fut.result()
"#,
    ),
    (
        "After",
        r#"    def enrich(self):
        threading.Thread(target=self._refresh).start()
        self.token = "after"
"#,
    ),
    (
        "OnePath",
        r#"    def enrich(self, fast):
        if fast:
            threading.Thread(target=self._refresh).start()
        self.token = "maybe after"
"#,
    ),
    (
        "InLoop",
        r#"    def enrich(self, items):
        for _ in items:
            self.token = "again"
            threading.Thread(target=self._refresh).start()
"#,
    ),
    (
        "Nested",
        r#"    def enrich(self):
        def go():
            threading.Thread(target=self._refresh).start()

        go()
        self.token = "after go"
"#,
    ),
    (
        "Elsewhere",
        r#"    def start(self):
        threading.Thread(target=self._refresh).start()

    def enrich(self):
        self.token = "first"
        threading.Thread(target=self._refresh).start()
"#,
    ),
];

/// A thread object whose start heki does not tie to a handoff (a `Thread` subclass's `run`),
/// running a writer that a handoff also starts.
const SUBCLASS_START: &str = r#"

class Worker(threading.Thread):
    def __init__(self, owner: "Owner"):
        super().__init__()
        self.owner = owner

    def run(self):
        self.owner.bump()


class Owner:
    def __init__(self):
        self._lock = threading.Lock()
        self.count = 0

    def bump(self):
        with self._lock:
            self.count += 1

    def kick(self):
        threading.Thread(target=self.bump).start()

    def enrich(self):
        self.count = 0
        Worker(self).start()
"#;

/// The module of [`START_ORDER`] and [`SUBCLASS_START`].
fn start_order_module() -> String {
    let mut out =
        String::from("import threading\nfrom concurrent.futures import ThreadPoolExecutor\n");
    for (class, methods) in START_ORDER {
        out.push_str(&format!(
            "\n\nclass {class}:\n    def __init__(self):\n        self._lock = threading.Lock()\n        \
             self.token = None\n\n    def _refresh(self):\n        with self._lock:\n            \
             self.token = \"new\"\n\n{methods}"
        ));
    }
    out + SUBCLASS_START
}

/// A write before every start of the threads that run the locked writer, in the function
/// making them (in a comprehension, by an executor's `submit`), runs before any of them, and is
/// not reported. A write after a start, after a start on one path, again in a loop starting one,
/// after a nested scope starting one was made, with the threads also started elsewhere, or with
/// a thread whose start heki does not see stays reported.
#[test]
fn a_write_before_every_start_of_the_threads_running_the_locked_writer_is_not_reported() {
    let p = Project::new("eff117_start_order");
    p.write("pkg/__init__.py", "")
        .write("pkg/start.py", &start_order_module());
    // Python 3.11 makes a comprehension its own scope: the threads start inside it.
    for version in ["py311", "py315"] {
        let diags = diagnostics(&p, &["--select", "EFF117", "--target-version", version]);
        let reported: Vec<_> = found(&diags).into_iter().map(|f| f.2).collect();
        assert_eq!(
            reported,
            [
                "After.enrich",
                "OnePath.enrich",
                "InLoop.enrich",
                "Nested.enrich",
                "Elsewhere.enrich",
                "Owner.enrich"
            ],
            "{version}: {diags:#?}"
        );
    }
}

/// A method defined in both branches of a version test, each definition writing before it starts
/// the thread running the locked writer.
const REDEFINED_START: &str = r#"import sys
import threading


class Cache:
    def __init__(self):
        self._lock = threading.Lock()
        self.token = None

    def _refresh(self):
        with self._lock:
            self.token = "new"

    if sys.version_info >= (3, 12):

        def enrich(self):
            self.token = "if branch"
            threading.Thread(target=self._refresh).start()

    else:

        def enrich(self):
            self.token = "else branch"
            threading.Thread(target=self._refresh).start()
"#;

/// Both definitions have the qualified name `Cache.enrich`, so the threads started in either one
/// belong to it, and one definition holds no instruction that starts the other's thread. Where
/// the threads start is then unknown, and the write before the start in each definition stays
/// reported.
#[test]
fn a_write_before_the_start_in_a_method_defined_twice_stays_reported() {
    let p = Project::new("eff117_redefined_start");
    p.write("pkg/__init__.py", "")
        .write("pkg/redefined.py", REDEFINED_START);
    for version in ["py311", "py315"] {
        let diags = diagnostics(&p, &["--select", "EFF117", "--target-version", version]);
        let target = "self.token->self._lock";
        assert_eq!(
            found(&diags),
            vec![
                d(
                    "pkg/redefined.py",
                    line_of(REDEFINED_START, "\"if branch\""),
                    "Cache.enrich",
                    target
                ),
                d(
                    "pkg/redefined.py",
                    line_of(REDEFINED_START, "\"else branch\""),
                    "Cache.enrich",
                    target
                ),
            ],
            "{version}: {diags:#?}"
        );
    }
}

/// Each class's thread entry `_work` writes `self.n` holding the lock and calls `_reset`, which
/// writes it holding none: the two meet only when two threads of `_work` can run at once for
/// one object, or `_reset` also runs on a main thread. Each row: the class, what its
/// constructor adds, and its methods starting the thread.
const ONE_THREAD: &[(&str, &str, &str)] = &[
    (
        "Alive",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "LocalTest",
        "",
        r#"    def start(self):
        t = self._t
        if t is None or not t.is_alive():
            t = threading.Thread(target=self._work, daemon=True)
            t.start()
            self._t = t
        return t
"#,
    ),
    (
        "Timer",
        "",
        r#"    def start(self):
        if self._t and self._t.is_alive():
            return
        self._t = threading.Timer(1.0, self._work)
        self._t.start()
"#,
    ),
    (
        "Built",
        "        threading.Thread(target=self._work).start()\n",
        "",
    ),
    (
        "PerRequest",
        "",
        r#"    def handle(self, request):
        threading.Thread(target=self._work).start()
"#,
    ),
    (
        "Below",
        "",
        r#"    def handle(self, request):
        self._spawn()

    def _spawn(self):
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "InLoop",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        for _ in range(4):
            self._t = threading.Thread(target=self._work)
            self._t.start()
"#,
    ),
    (
        "InComprehension",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        [threading.Thread(target=self._work).start() for _ in range(4)]
"#,
    ),
    (
        "StarterInLoop",
        "",
        r#"    def handle(self, requests):
        for _ in requests:
            self._spawn()

    def _spawn(self):
        threading.Thread(target=self._work).start()
"#,
    ),
    (
        "Submit",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = self._pool.submit(self._work)
"#,
    ),
    (
        "Map",
        "",
        r#"    def start(self):
        list(self._pool.map(self._work_item, [1, 2]))

    def _work_item(self, item):
        self._work()
"#,
    ),
    (
        "ToThread",
        "",
        r#"    async def start(self):
        await asyncio.to_thread(self._work)
"#,
    ),
    (
        "TwoEntries",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
        threading.Thread(target=self._other).start()

    def _other(self):
        self._reset()
"#,
    ),
    (
        "AfterStart",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()

    def restart(self):
        self.start()
        self._reset()
"#,
    ),
    (
        "BuiltThenCalled",
        "        self._t = threading.Thread(target=self._work)\n        self._t.start()\n        \
         self._reset()\n",
        "",
    ),
    (
        "StartedThenCalled",
        "        self.start()\n        self._reset()\n",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "CalledThenStarted",
        "        self._reset()\n        self.start()\n",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "OtherAttr",
        "        self._u = None\n",
        r#"    def start(self):
        if self._u is not None and self._u.is_alive():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "NotTested",
        "",
        r#"    def start(self):
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "Overridden",
        "",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "Indirect",
        "",
        r#"    def start(self):
        if self.running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()

    def running(self):
        return self.is_running()
"#,
    ),
    (
        "Unresolved",
        "",
        r#"    def start(self):
        if self.ready():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "BuiltAndTested",
        "        threading.Thread(target=self._work).start()\n",
        r#"    def start(self):
        if self.is_running():
            return
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
    (
        "BothEdges",
        "",
        r#"    def start(self):
        if self.is_running():
            print("again")
        self._t = threading.Thread(target=self._work)
        self._t.start()
"#,
    ),
];

/// The module-level shapes: a thread started once in the module body and one a function
/// starts after finding the thread a global holds not alive, each writing a global; a thread
/// started from a method writing a global; `threading.Thread` subclasses whose `run` writes an
/// attribute of the thread object, also runs when called by hand, or writes a global; threads
/// started in a constructor changing a dict their class body binds (by calls), without and with
/// the constructor binding the instance's own; and `threading.Thread` subclasses changing a list
/// handed to them, a copy they make, and a dict their class body binds.
const ONE_THREAD_MODULE: &str = r#"

_mlock = threading.Lock()
_ticks = 0


def _tick():
    global _ticks
    with _mlock:
        _ticks += 1
    _clear_ticks()


def _clear_ticks():
    global _ticks
    _ticks = 0


threading.Thread(target=_tick).start()


def _ping(n):
    global _ticks
    _ticks = 0
    if n:
        _pong(n - 1)


def _pong(n):
    _ping(n)

_poll_thread = None
_polls = 0


def ensure_polling():
    global _poll_thread
    if _poll_thread is not None and _poll_thread.is_alive():
        return
    _poll_thread = threading.Thread(target=_poll)
    _poll_thread.start()


def _poll():
    global _polls
    with _mlock:
        _polls += 1
    _reset_polls()


def _reset_polls():
    global _polls
    _polls = 0


_total = 0


class GlobalFromMethod:
    def __init__(self):
        self._t = None

    def start(self):
        if self._t is not None and self._t.is_alive():
            return
        self._t = threading.Thread(target=self._count)
        self._t.start()

    def _count(self):
        global _total
        with _mlock:
            _total += 1
        _clear_total()


def _clear_total():
    global _total
    _total = 0


class AlwaysStarts(Overridden):
    def is_running(self):
        return False


class Worker(threading.Thread):
    def __init__(self):
        super().__init__()
        self._lock = threading.Lock()
        self.n = 0

    def run(self):
        with self._lock:
            self.n += 1
        self._reset()

    def _reset(self):
        self.n = 0


class DirectRun(threading.Thread):
    def __init__(self):
        super().__init__()
        self._lock = threading.Lock()
        self.n = 0

    def run(self):
        with self._lock:
            self.n += 1
        self._reset()

    def _reset(self):
        self.n = 0

    def again(self):
        self.run()


_runs = 0


class GlobalRun(threading.Thread):
    def run(self):
        global _runs
        with _mlock:
            _runs += 1
        self._clear()

    def _clear(self):
        global _runs
        _runs = 0


def _new_dict():
    return {}


class ClassCache:
    cache: dict = _new_dict()
    hits: dict = _new_dict()

    def __init__(self, url):
        self.url = url
        threading.Thread(target=self._loop).start()

    def _loop(self):
        self._store()
        with _mlock:
            self.cache.clear()

    def _store(self):
        self.cache[self.url] = self.url


class OwnCache:
    cache: dict = {}

    def __init__(self, url):
        self.url = url
        self.cache = {}
        threading.Thread(target=self._loop).start()

    def _loop(self):
        self._store()
        with _mlock:
            self.cache.clear()

    def _store(self):
        self.cache[self.url] = self.url


class HandedResults(threading.Thread):
    def __init__(self, results: list):
        super().__init__()
        self.results = results

    def run(self):
        self._save()
        with _mlock:
            self.results.clear()

    def _save(self):
        self.results.append(1)


class OwnResults(threading.Thread):
    def __init__(self, results: list):
        super().__init__()
        self.results = list(results)
        self.n = 0

    def run(self):
        self._save()
        with _mlock:
            self.results.clear()

    def _save(self):
        self.results.append(1)


class ClassSeen(threading.Thread):
    seen: dict = {}

    def run(self):
        self._record()
        with _mlock:
            self.seen.clear()

    def _record(self):
        self.seen[1] = True
"#;

fn one_thread_module() -> String {
    let mut out = String::from(
        "import asyncio\nimport threading\nfrom concurrent.futures import ThreadPoolExecutor\n",
    );
    for (class, init, methods) in ONE_THREAD {
        out.push_str(&format!(
            "\n\nclass {class}:\n    def __init__(self):\n        self._lock = threading.Lock()\n        \
             self.n = 0\n        self._t = None\n        self._pool = ThreadPoolExecutor()\n{init}\n    \
             def is_running(self):\n        return self._t is not None and self._t.is_alive()\n\n    \
             def _work(self):\n        with self._lock:\n            self.n += 1\n        \
             self._reset()\n\n    def _reset(self):\n        self.n = 0\n\n{methods}"
        ));
    }
    out + ONE_THREAD_MODULE
}

/// An entry with at most one live thread for the state: a start that finds the thread it keeps
/// not alive (by a test of its own or a method on `self` returning one), a start in a
/// constructor or in a module body, and the `run` of a `threading.Thread` subclass for its own
/// attribute. Two writes on that one thread never meet. A thread per call, a start one call
/// below, in a loop or a comprehension, a starter called in a loop, pool and `to_thread`
/// handoffs, two entries reaching the writer, a global written from threads started per
/// object, a write after the start on the caller's thread, a test of another attribute, a test
/// a subclass overrides to return false, a test through two calls or through a method heki
/// does not resolve, a constructor start beside a tested one, no test, a start on both edges of
/// the test, a `run` also called by hand, a `run` writing a global, a write in a cycle no
/// project code enters, a call on `self` after the start in a constructor (made there or through
/// a start with the test), a change of a container a class body binds, and one of a list handed
/// to a `Thread` subclass stay reported. A call before the start in a constructor, and a change
/// of a container the instance makes, are not.
#[test]
fn an_entry_with_at_most_one_live_thread_is_not_reported_against_itself() {
    let p = Project::new("eff117_one_thread");
    p.write("pkg/__init__.py", "")
        .write("pkg/one.py", &one_thread_module());
    // Python 3.11 makes a comprehension its own scope: the threads start inside it.
    for version in ["py311", "py315"] {
        let diags = diagnostics(&p, &["--select", "EFF117", "--target-version", version]);
        let mut reported: Vec<_> = found(&diags).into_iter().map(|f| f.2).collect();
        reported.sort();
        assert_eq!(
            reported,
            [
                "AfterStart._reset",
                "Below._reset",
                "BothEdges._reset",
                "BuiltAndTested._reset",
                "BuiltThenCalled._reset",
                "ClassCache._store",
                "ClassSeen._record",
                "DirectRun._reset",
                "GlobalRun._clear",
                "HandedResults._save",
                "InComprehension._reset",
                "InLoop._reset",
                "Indirect._reset",
                "Map._reset",
                "NotTested._reset",
                "OtherAttr._reset",
                "Overridden._reset",
                "PerRequest._reset",
                "StartedThenCalled._reset",
                "StarterInLoop._reset",
                "Submit._reset",
                "ToThread._reset",
                "TwoEntries._reset",
                "Unresolved._reset",
                "_clear_total",
                "_ping",
            ],
            "{version}: {diags:#?}"
        );
    }
}

/// A scheduler that only the generation thread of its manager calls, both its unlocked writer
/// and its locked one (directly, and through a helper), where the manager starts that thread
/// only after a method of its own found the thread it keeps not alive. A start per request
/// reaches that method, so the start is made many times, but never while the thread runs.
const SCHEDULER: &str = r#"import threading


class Scheduler:
    def __init__(self):
        self._lock = threading.Lock()
        self.waiting = {}
        self.tokens = 0

    def add_waiting_request(self, rid, request):
        self.waiting[rid] = request

    def schedule_batch(self):
        return self._infer_request_tokens()

    def _infer_request_tokens(self):
        self.tokens = len(self.waiting)
        return self.tokens

    def clear_cancelled_requests(self):
        with self._lock:
            self.waiting.clear()
            self.tokens = 0


class Manager:
    def __init__(self):
        self.scheduler = Scheduler()
        self._generation_thread = None

    def is_running(self):
        return self._generation_thread is not None and self._generation_thread.is_alive()

    def start(self):
        if self.is_running():
            return
        self._generation_thread = threading.Thread(target=self._run_generation_loop)
        self._generation_thread.start()

    def _run_generation_loop(self):
        while True:
            self.scheduler.add_waiting_request(1, None)
            self.scheduler.schedule_batch()
            self.scheduler.clear_cancelled_requests()
"#;

const SERVING: &str = r#"from pkg.manager import Manager


def init_cb(manager: Manager) -> None:
    manager.start()


def completion(manager: Manager) -> None:
    init_cb(manager)


def chat_completion(manager: Manager) -> None:
    init_cb(manager)
"#;

/// The scheduler's writers run only on the manager's generation thread, which the manager
/// starts only when the thread it keeps is not alive: not reported. Without that test, a
/// request starts a second generation thread, and both writes are reported.
#[test]
fn writers_that_only_the_one_generation_thread_runs_are_not_reported() {
    let p = Project::new("eff117_generation_thread");
    p.write("pkg/__init__.py", "")
        .write("pkg/manager.py", SCHEDULER)
        .write("pkg/serving.py", SERVING);
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![]);
    p.write(
        "pkg/manager.py",
        &SCHEDULER.replace("        if self.is_running():\n            return\n", ""),
    );
    let target = |state: &str| format!("{state}->self._lock");
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        vec![
            d(
                "pkg/manager.py",
                line_of(SCHEDULER, "self.waiting[rid] = request"),
                "Scheduler.add_waiting_request",
                &target("self.waiting")
            ),
            d(
                "pkg/manager.py",
                line_of(SCHEDULER, "self.tokens = len(self.waiting)"),
                "Scheduler._infer_request_tokens",
                &target("self.tokens")
            ),
        ]
    );
}

/// Conditions made on a lock: a write holding the condition and a write holding its lock hold
/// one lock, and the report names the lock. A condition stays its own lock where heki finds no
/// named thread lock in it (none, a new lock, a value of unknown type), where a method binds the
/// attribute otherwise or on another lock, and where a function rebinds the global.
const CONDITIONS: &str = r#"import threading

_LOCK = threading.Lock()
_COND = threading.Condition(_LOCK)
_OWN = threading.Condition()
_NEW = threading.Condition(threading.Lock())
_SWAPPED = threading.Condition(_LOCK)
_TWICE = threading.Lock()
_TWICE = threading.Lock()
_REBOUND = threading.Condition(_TWICE)
seen: list[str] = []
owned: list[str] = []
made: list[str] = []
swapped: list[str] = []
rebound: list[str] = []


def _feed() -> None:
    with _COND:
        seen.append("x")
    with _OWN:
        owned.append("x")
    with _NEW:
        made.append("x")
    with _SWAPPED:
        swapped.append("x")
    with _REBOUND:
        rebound.append("x")


def start() -> None:
    threading.Thread(target=_feed).start()


def clear_locked() -> None:
    with _LOCK:
        seen.clear()


def clear() -> None:
    seen.clear()
    owned.clear()
    made.clear()
    swapped.clear()
    rebound.clear()


def swap() -> None:
    global _SWAPPED
    _SWAPPED = threading.Condition()


class Device:
    def __init__(self, holder) -> None:
        self._lock = threading.Lock()
        self._other = threading.Lock()
        self._cond = threading.Condition(self._lock)
        self._mixed = threading.Condition(self._lock)
        self._paired = threading.Condition(self._lock)
        self._local = threading.Condition(threading.Lock())
        self._given = threading.Condition(holder)
        holder.value = 1
        self.buffer: list[int] = []
        self.mixed: list[int] = []
        self.paired: list[int] = []
        self.local: list[int] = []
        self.given: list[int] = []

    def start(self) -> None:
        threading.Thread(target=self._feed, daemon=True).start()

    def _feed(self) -> None:
        with self._cond:
            self.buffer.append(1)
        with self._mixed:
            self.mixed.append(1)
        with self._paired:
            self.paired.append(1)
        with self._local:
            self.local.append(1)
        with self._given:
            self.given.append(1)

    def restart(self) -> None:
        self._cond = threading.Condition(self._lock)
        self._paired = threading.Condition(self._other)

    def reopen(self) -> None:
        self._mixed = threading.Condition()

    def drain(self) -> None:
        with self._lock:
            self.buffer.clear()

    def reset(self) -> None:
        self.buffer.clear()
        self.mixed.clear()
        self.paired.clear()
        self.local.clear()
        self.given.clear()


class Sub(Device):
    def __init__(self, holder) -> None:
        super().__init__(holder)
        self.extra: list[int] = []

    def begin(self) -> None:
        threading.Thread(target=self._more, daemon=True).start()

    def _more(self) -> None:
        with self._cond:
            self.extra.append(1)

    def wipe(self) -> None:
        self.extra.clear()
"#;

/// Locks taken one inside another: a write holding both, or the inner one, holds a lock, and
/// a report against such a write names the outermost lock.
const NESTED: &str = r#"import threading


class Port:
    def __init__(self) -> None:
        self._open_lock = threading.Lock()
        self._lock = threading.Lock()
        self.port = None
        self.count = 0

    def start(self) -> None:
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self) -> None:
        with self._lock:
            self.count += 1
        self.port = 1

    def close(self) -> None:
        with self._open_lock:
            with self._lock:
                self.count = 0
                self.port = None
"#;

#[test]
fn a_condition_holds_the_lock_it_is_made_on_and_nested_locks_hold_each() {
    let p = Project::new("eff117_conditions");
    p.write("pkg/__init__.py", "")
        .write("pkg/cond.py", CONDITIONS)
        .write("pkg/nested.py", NESTED);
    let diags = diagnostics(&p, SELECT);
    let at = |needle: &str| line_of(CONDITIONS, needle);
    let clear = at("def clear() -> None:");
    let reset = at("    def reset(self) -> None:");
    let mut expected = vec![
        d(
            "pkg/cond.py",
            clear + 1,
            "clear",
            "pkg.cond.seen->pkg.cond._LOCK",
        ),
        d(
            "pkg/cond.py",
            clear + 2,
            "clear",
            "pkg.cond.owned->pkg.cond._OWN",
        ),
        d(
            "pkg/cond.py",
            clear + 3,
            "clear",
            "pkg.cond.made->pkg.cond._NEW",
        ),
        d(
            "pkg/cond.py",
            clear + 4,
            "clear",
            "pkg.cond.swapped->pkg.cond._SWAPPED",
        ),
        d(
            "pkg/cond.py",
            clear + 5,
            "clear",
            "pkg.cond.rebound->pkg.cond._REBOUND",
        ),
        d(
            "pkg/cond.py",
            reset + 1,
            "Device.reset",
            "self.buffer->self._lock",
        ),
        d(
            "pkg/cond.py",
            reset + 2,
            "Device.reset",
            "self.mixed->self._mixed",
        ),
        d(
            "pkg/cond.py",
            reset + 3,
            "Device.reset",
            "self.paired->self._paired",
        ),
        d(
            "pkg/cond.py",
            reset + 4,
            "Device.reset",
            "self.local->self._local",
        ),
        d(
            "pkg/cond.py",
            reset + 5,
            "Device.reset",
            "self.given->self._given",
        ),
        d(
            "pkg/cond.py",
            at("        self.extra.clear()"),
            "Sub.wipe",
            "self.extra->self._lock",
        ),
        d(
            "pkg/nested.py",
            line_of(NESTED, "        self.port = 1"),
            "Port._read",
            "self.port->self._open_lock",
        ),
    ];
    expected.sort();
    assert_eq!(found(&diags), expected, "{diags:#?}");
}

/// Process state: a capture of fd 2 and a change of the environment, done holding the lock in
/// one thread's writer and without it in the other's (the request's toy).
const PROCESS_STATE: &str = r#""""EFF117 and state that belongs to the process (fd 2, os.environ, cwd) rather than to an object."""

from __future__ import annotations

import os
import tempfile
import threading

PROCESS_STATE_LOCK = threading.Lock()
_COUNTS: dict[str, int] = {}


def format_code(text: str) -> str:
    """Writer holding the lock."""
    with PROCESS_STATE_LOCK:
        saved = os.dup(2)
        os.environ["BLACK_CACHE_DIR"] = "/tmp/x"
        _COUNTS["format"] = _COUNTS.get("format", 0) + 1
        os.dup2(saved, 2)
    return text


def parse_proto(text: str) -> str:
    """The same writes without the lock."""
    saved = os.dup(2)
    with tempfile.TemporaryFile() as capture:
        os.dup2(capture.fileno(), 2)
        os.environ["BLACK_CACHE_DIR"] = "/tmp/y"
        _COUNTS["format"] = _COUNTS.get("format", 0) + 1
        os.dup2(saved, 2)
    return text


def run_both() -> None:
    first = threading.Thread(target=format_code, args=("a",))
    second = threading.Thread(target=parse_proto, args=("b",))
    first.start()
    second.start()
    first.join()
    second.join()
"#;

#[test]
fn process_state_written_without_the_lock_is_reported_per_piece() {
    let p = Project::new("eff117_process_state");
    p.write("pkg/__init__.py", "")
        .write("pkg/process_state.py", PROCESS_STATE);
    let diags = diagnostics(&p, SELECT);
    let at = |needle: &str| line_of(PROCESS_STATE, needle);
    let lock = "pkg.process_state.PROCESS_STATE_LOCK";
    let path = "pkg/process_state.py";
    let mut expected = vec![
        d(
            path,
            at("dup2(capture"),
            "parse_proto",
            &format!("fd 2->{lock}"),
        ),
        d(
            path,
            at("\"/tmp/y\""),
            "parse_proto",
            &format!("os.environ->{lock}"),
        ),
        d(
            path,
            29,
            "parse_proto",
            &format!("pkg.process_state._COUNTS->{lock}"),
        ),
    ];
    expected.sort();
    assert_eq!(found(&diags), expected, "{diags:#?}");
    let fd = diags.iter().find(|d| d["line"] == at("dup2(capture"));
    let message = fd.unwrap()["message"].as_str().unwrap();
    assert!(
        message.starts_with(&format!("`parse_proto` changes fd 2 where heki finds no lock held, while `format_code` changes it holding `{lock}`")),
        "{message}"
    );
}

/// Every piece of process state the catalog names, written holding the lock by one thread's
/// writer and without it by the other's; writes that change no piece (a binding of another
/// mapping to `os.environ`, which is the module attribute's write, a write to `sys.stdout`, a
/// descriptor that is no constant or is unpacked, a call of `locale.setlocale` that passes no
/// locale or `None` and so reads it) are not.
const PROCESS_PIECES: &str = r#"import contextlib
import locale
import os
import sys
import threading
import warnings
from os import chdir, environ

LOCK = threading.Lock()


def locked(log, fds) -> None:
    with LOCK:
        os.environ["HOME"] = "/a"
        os.dup2(fds[0], 1)
        sys.stdout = log
        os.chdir("/a")
        sys.path.append("/a")
        sys.modules["plugin"] = log
        warnings.simplefilter("ignore")
        os.umask(0o22)
        locale.setlocale(locale.LC_ALL, "C")
        os.environ = {}


def unlocked(log, fds, fd) -> None:
    os.putenv("HOME", "/b")
    os.dup2(fds[0], fd2=1)
    os.dup2(fds[0], fd)
    os.dup2(*fds)
    sys.stderr = log
    sys.stdout = log
    sys.stdout.write("b")
    os.chdir("/b")
    sys.path.insert(0, "/b")
    sys.modules.pop("plugin")
    warnings.filterwarnings("ignore", category=DeprecationWarning)
    os.umask(0o77)
    locale.setlocale(locale.LC_ALL, "")
    os.environ = {}
    locale.setlocale(locale.LC_ALL)
    locale.setlocale(locale.LC_NUMERIC, None)
    locale.setlocale(locale.LC_CTYPE, locale=None)


def updated() -> None:
    environ.update(HOME="/b")


def deleted() -> None:
    del os.environ["HOME"]


def moved() -> None:
    chdir("/c")


def entered() -> None:
    with contextlib.chdir("/d"):
        print(os.listdir("."))


def start(log, fds, fd) -> None:
    threading.Thread(target=locked, args=(log, fds)).start()
    threading.Thread(target=unlocked, args=(log, fds, fd)).start()
    threading.Thread(target=updated).start()
    threading.Thread(target=deleted).start()
    threading.Thread(target=moved).start()
    threading.Thread(target=entered).start()
"#;

#[test]
fn every_piece_of_process_state_is_its_own_shared_state() {
    let p = Project::new("eff117_process_pieces");
    p.write("pkg/__init__.py", "")
        .write("pkg/pieces.py", PROCESS_PIECES);
    let diags = diagnostics(&p, SELECT);
    let at = |needle: &str| line_of(PROCESS_PIECES, needle);
    let in_fn = |needle: &str, f: &str, state: &str| {
        d(
            "pkg/pieces.py",
            at(needle),
            f,
            &format!("{state}->pkg.pieces.LOCK"),
        )
    };
    let row = |needle: &str, state: &str| in_fn(needle, "unlocked", state);
    let mut expected = vec![
        row("os.putenv", "os.environ"),
        in_fn("environ.update", "updated", "os.environ"),
        in_fn("del os.environ", "deleted", "os.environ"),
        row("fd2=1", "fd 1"),
        d(
            "pkg/pieces.py",
            at("sys.stderr = log") + 1,
            "unlocked",
            "sys.stdout->pkg.pieces.LOCK",
        ),
        row("os.chdir(\"/b\")", "the working directory"),
        in_fn("chdir(\"/c\")", "moved", "the working directory"),
        in_fn(
            "contextlib.chdir(\"/d\")",
            "entered",
            "the working directory",
        ),
        row("sys.path.insert", "sys.path"),
        row("sys.modules.pop", "sys.modules"),
        row("warnings.filterwarnings", "the warning filters"),
        row("os.umask(0o77)", "the umask"),
        row("locale.setlocale(locale.LC_ALL, \"\")", "the locale"),
        // A binding of `os.environ` changes no variable: it is the module attribute's write.
        d(
            "pkg/pieces.py",
            at("locale.setlocale(locale.LC_ALL, \"\")") + 1,
            "unlocked",
            "os.environ->pkg.pieces.LOCK",
        ),
    ];
    expected.sort();
    assert_eq!(found(&diags), expected, "{diags:#?}");
    let words = diags.iter().find(|d| d["line"] == at("os.umask(0o77)"));
    let message = words.unwrap()["message"].as_str().unwrap();
    assert!(
        message.starts_with("`unlocked` changes the umask where"),
        "{message}"
    );
    let code = diags.iter().find(|d| d["line"] == at("sys.path.insert"));
    let message = code.unwrap()["message"].as_str().unwrap();
    assert!(
        message.starts_with("`unlocked` changes `sys.path` where"),
        "{message}"
    );
}

/// Pieces of process state that do not meet: one thread changing the environment holding the
/// lock and another changing fd 2 without it, writes of both under one lock, and an unlocked
/// write before the threads start.
const PROCESS_APART: &str = r#"import os
import threading

LOCK = threading.Lock()


def environment() -> None:
    with LOCK:
        os.environ["MODE"] = "a"


def descriptor(fd: int) -> None:
    os.dup2(fd, 2)


def both(fd: int) -> None:
    with LOCK:
        os.dup2(fd, 3)
        os.chdir("/a")


def again(fd: int) -> None:
    with LOCK:
        os.dup2(fd, 3)
        os.chdir("/b")


def start(fd: int) -> None:
    os.umask(0o22)
    threading.Thread(target=environment).start()
    threading.Thread(target=descriptor, args=(fd,)).start()
    threading.Thread(target=both, args=(fd,)).start()
    threading.Thread(target=again, args=(fd,)).start()
    threading.Thread(target=masked).start()


def masked() -> None:
    with LOCK:
        os.umask(0o77)
"#;

#[test]
fn process_state_apart_locked_or_unthreaded_is_not_reported() {
    let p = Project::new("eff117_process_apart");
    p.write("pkg/__init__.py", "")
        .write("pkg/apart.py", PROCESS_APART);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(found(&diags), vec![], "{diags:#?}");
}

/// A `write-owners` contract guarding `sys.stdout` leaves its writes to `MUT201`, as it did for
/// the module attribute before it was a piece of process state.
#[test]
fn a_contract_guarding_a_stream_leaves_its_writes_to_the_contract() {
    let p = Project::new("eff117_process_contract");
    p.write("pkg/__init__.py", "")
        .write("pkg/pieces.py", PROCESS_PIECES)
        .write(
            "pyproject.toml",
            "[project]\nname = \"pkg\"\n\n[[tool.heki.write-owners]]\nname = \"streams\"\n\
             targets = [\"sys.stdout\"]\nguarded-by = \"pkg.pieces.LOCK\"\n",
        );
    let diags = diagnostics(&p, &["--select", "EFF117,MUT201"]);
    let stdout = |d: &&Value| {
        d["rule_code"] == "EFF117" && d["target"].as_str().unwrap().starts_with("sys.stdout")
    };
    assert_eq!(diags.iter().filter(stdout).count(), 0, "{diags:#?}");
}

/// A global the module body assigns holding the lock, at import, before any thread starts: that
/// write is no guard of the global, so the writes without the lock in functions a thread runs
/// are not reported.
#[test]
fn a_write_the_module_body_makes_holding_the_lock_guards_nothing() {
    let p = Project::new("eff117_module_body_lock");
    p.write("pkg/__init__.py", "").write(
        "pkg/state.py",
        "import threading\n\n_lock = threading.Lock()\n_count = 0\n\nwith _lock:\n    _count = 1\n\n\ndef bump() -> None:\n    global _count\n    _count += 1\n\n\ndef reset() -> None:\n    global _count\n    _count = 0\n\n\ndef start() -> None:\n    threading.Thread(target=bump, daemon=True).start()\n",
    );
    assert_eq!(found(&diagnostics(&p, SELECT)), vec![]);
}

/// Lazy initializations of an attribute every built instance holds bound to an object its
/// methods make, which no run on a shared instance takes: under a `None` test of `getattr` with a
/// `None` default (read into a local first, or not), of the attribute itself, and under a
/// presence test. A subclass whose constructor calls the base class's through `super()`, or that
/// has no constructor of its own, builds its instances holding it too, and so does a dataclass
/// whose `__post_init__` binds it.
const HELD_ONCE_BUILT: &str = r#"import threading
from dataclasses import dataclass
from pathlib import Path


class Supervisor:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[Path, str] = {}

    def reserve(self, path: Path) -> None:
        pending = getattr(self, "_pending", None)
        if pending is None:
            pending = {}
            self._pending = pending
        with self._lock:
            pending[path] = "x"

    def finish(self, path: Path) -> None:
        with self._lock:
            self._pending[path] = "done"


class Extended(Supervisor):
    def __init__(self) -> None:
        super().__init__()
        self.extra = 1


class Labelled(Supervisor):
    label = "x"


class Restarted(Supervisor):
    def __init__(self) -> None:
        super().__init__()
        self._pending = {}


def supervise(paths: list[Path]) -> None:
    sup = Supervisor()
    for p in paths:
        threading.Thread(target=sup.reserve, args=(p,)).start()
    sup.finish(paths[0])


class Inline:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Direct:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if self._pending is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Present:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if not hasattr(self, "_pending"):
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


@dataclass
class Tracker:
    name: str

    def __post_init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"
"#;

/// The same lazy initializations where a shared instance may lack the attribute or hold `None`,
/// or may hold an object handed in: a method stores `None`, only the lazy store binds it, the
/// class body binds `None`, a method deletes it, the test is of truthiness (an empty dict is
/// false), a subclass's constructor skips the base class's, the constructor stores a parameter
/// that may be `None` or annotates the attribute as allowing `None`, and the test is of another
/// object's attribute. Also where the constructor binds it on some paths only, a method pops
/// it out of the instance's `__dict__`, a function of another module deletes it, pickle
/// rebuilds the instance from a state without it, and a dataclass subclass's generated
/// constructor does not run the base class's, a decorator heki does not know may replace the
/// constructor, the class derives from a class outside the project, a class method makes an
/// instance through `cls.__new__(cls)`, and a setup method, not the constructor, binds it. A subclass's constructor that starts a thread before it
/// runs the base class's takes its own lazy initialization, while the base class's methods
/// still see the attribute held.
const MAY_BE_UNSET: &str = r#"import threading
from dataclasses import dataclass


class ResetToNone:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def close(self) -> None:
        with self._lock:
            self._pending = None


class OnlyLazy:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class ClassLevelNone:
    _pending = None

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if self._pending is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Deleted:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def drop(self) -> None:
        del self._pending


class FalsyTest:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if not self._pending:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Base:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class SkipsBase(Base):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        threading.Thread(target=self.finish).start()


class GivenOrNone:
    def __init__(self, pending: dict[str, str] | None = None) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Optional:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] | None = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Adopted:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def adopt(self, other: "Adopted") -> None:
        if other._pending is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Eager:
    def __init__(self, eager: bool = False) -> None:
        self._lock = threading.Lock()
        if eager:
            self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Popped:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def clear(self) -> None:
        self.__dict__.pop("_pending", None)


class Expired:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Pickled:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def __getstate__(self) -> dict[str, object]:
        state = self.__dict__.copy()
        del state["_lock"], state["_pending"]
        return state

    def __setstate__(self, state: dict[str, object]) -> None:
        self.__dict__.update(state)
        self._lock = threading.Lock()


class Keeper:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


@dataclass
class NamedKeeper(Keeper):
    name: str


def registered(cls: type) -> type:
    return cls


@registered
class Registered:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Runner(threading.Thread):
    def __init__(self) -> None:
        super().__init__()
        self._lock = threading.Lock()
        self._pending = {}

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def run(self) -> None:
        self.finish()


class Cloned:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    @classmethod
    def restored(cls) -> "Cloned":
        other = cls.__new__(cls)
        other._lock = threading.Lock()
        return other


class Configured:
    def setup(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Started:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class EarlyStart(Started):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        threading.Thread(target=self.finish).start()
        if getattr(self, "_pending", None) is None:
            self._pending = {}
        super().__init__()
"#;

/// A function of another module deleting the attribute of [`MAY_BE_UNSET`]'s `Expired`.
const EXPIRES: &str = r#"from pkg.unset import Expired


def expire(entry: Expired) -> None:
    del entry._pending
"#;

/// The line of the last of `needles`, each the first line holding it after the one before.
fn line_along(source: &str, needles: &[&str]) -> u64 {
    let lines: Vec<&str> = source.lines().collect();
    let mut at = 0;
    for needle in needles {
        let found = lines[at..].iter().position(|l| l.contains(needle));
        at += found.unwrap_or_else(|| panic!("{needle} in {needles:?}")) + 1;
    }
    at as u64
}

#[test]
fn a_lazy_initialization_of_an_attribute_every_built_instance_holds_is_not_reported() {
    let p = Project::new("eff117_held_once_built");
    p.write("pkg/__init__.py", "")
        .write("pkg/held.py", HELD_ONCE_BUILT)
        .write("pkg/unset.py", MAY_BE_UNSET)
        .write("pkg/expire.py", EXPIRES);
    let diags = diagnostics(&p, SELECT);
    let lazy = |class: &str, method: &str| {
        d(
            "pkg/unset.py",
            line_along(
                MAY_BE_UNSET,
                &[
                    &format!("class {class}"),
                    &format!("def {method}"),
                    "self._pending = {}",
                ],
            ),
            &format!("{class}.{method}"),
            "self._pending->self._lock",
        )
    };
    let mut expected = vec![
        lazy("ResetToNone", "reserve"),
        lazy("OnlyLazy", "reserve"),
        lazy("ClassLevelNone", "reserve"),
        lazy("Deleted", "reserve"),
        d(
            "pkg/unset.py",
            line_of(MAY_BE_UNSET, "del self._pending"),
            "Deleted.drop",
            "self._pending->self._lock",
        ),
        lazy("FalsyTest", "reserve"),
        lazy("Base", "reserve"),
        lazy("GivenOrNone", "reserve"),
        lazy("Optional", "reserve"),
        lazy("Adopted", "adopt"),
        lazy("Eager", "reserve"),
        lazy("Popped", "reserve"),
        lazy("Expired", "reserve"),
        lazy("Pickled", "reserve"),
        lazy("Keeper", "reserve"),
        lazy("Registered", "reserve"),
        lazy("Runner", "reserve"),
        lazy("Cloned", "reserve"),
        lazy("Configured", "reserve"),
        lazy("EarlyStart", "__init__"),
    ];
    expected.sort();
    assert_eq!(found(&diags), expected, "{diags:#?}");
}

/// Lazy initializations of an attribute every built instance holds bound to a value that is
/// never `None`: the class derives from a base that binds no name (`ABC`, `Generic`, a protocol
/// of the project), or the constructor binds a parameter annotated with a class, or a value a
/// test finds set (`given or {}`, `given if given is not None else {}`, the fall-through past
/// `if given is None: given = {}` or `if not given: given = {}`).
const HELD_GIVEN: &str = r#"import threading
from abc import ABC
from typing import Generic, Protocol, TypeVar

T = TypeVar("T")


class Abstract(ABC):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self, key: str) -> None:
        pending = getattr(self, "_pending", None)
        if pending is None:
            pending = {}
            self._pending = pending
        with self._lock:
            pending[key] = "x"

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Boxed(Generic[T]):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Sink(Protocol):
    def finish(self) -> None: ...


class Worker(Sink):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Typed:
    def __init__(self, pending: dict[str, str]) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Defaulted:
    def __init__(self, pending: dict[str, str] | None = None) -> None:
        self._lock = threading.Lock()
        self._pending = pending or {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Unless:
    def __init__(self, pending: dict[str, str] | None = None) -> None:
        self._lock = threading.Lock()
        self._pending = pending if pending is not None else {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Filled:
    def __init__(self, pending: dict[str, str] | None = None) -> None:
        self._lock = threading.Lock()
        if pending is None:
            pending = {}
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Emptied:
    def __init__(self, pending: dict[str, str] | None = None) -> None:
        self._lock = threading.Lock()
        if not pending:
            pending = {}
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"
"#;

/// The same lazy initializations where an instance may hold `None` or lack the attribute: a
/// method of a class deriving from `ABC` stores `None`, the constructor binds a parameter whose
/// annotation allows `None` through a type alias or that has a `None` default, one a test of
/// another value picks, or what a function returning `None` at times gives, a parameter whose
/// annotation is a nullable alias another module defines, `Hashable` of `collections.abc` or
/// `typing_extensions` (`None` is hashable), or a protocol `None` satisfies, one whose default
/// is a constant holding `None`, a method binds a parameter that may be `None`, and a method
/// makes a copy through the class's `__new__`, also as
/// `self.__class__.__new__(self.__class__)`, without the attribute.
const MAY_HOLD_NONE: &str = r#"import threading
from abc import ABC
from collections.abc import Hashable
from typing import Protocol

import typing_extensions

from pkg.aliases import MaybeQueued

MaybePending = dict[str, str] | None
DEFAULT_PENDING = None


class PendingKey(Protocol):
    def __hash__(self) -> int: ...

    def __eq__(self, other: object) -> bool: ...


class AbstractReset(ABC):
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def close(self) -> None:
        with self._lock:
            self._pending = None


class Aliased:
    def __init__(self, pending: MaybePending) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class ImplicitOptional:
    def __init__(self, pending: dict[str, str] = None) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Flagged:
    def __init__(self, pending: dict[str, str] | None, keep: bool) -> None:
        self._lock = threading.Lock()
        self._pending = pending if keep else {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


def load(path: str) -> dict[str, str] | None:
    with open(path) as f:
        return dict(line.split("=", 1) for line in f) or None


class Loaded:
    def __init__(self, path: str) -> None:
        self._lock = threading.Lock()
        try:
            pending = load(path)
        except OSError:
            pending = {}
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Replaced:
    def __init__(self, pending: dict[str, str]) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def replace(self, pending: dict[str, str] | None) -> None:
        self._pending = pending


class ImportedAlias:
    def __init__(self, pending: MaybeQueued) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Keyed:
    def __init__(self, pending: Hashable) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = ("local", id(self))

    def finish(self) -> None:
        with self._lock:
            self._pending = ("remote", id(self))


class Labeled:
    def __init__(self, pending: typing_extensions.Hashable) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = ("local", id(self))

    def finish(self) -> None:
        with self._lock:
            self._pending = ("remote", id(self))


class Structural:
    def __init__(self, pending: PendingKey) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = ("local", id(self))

    def finish(self) -> None:
        with self._lock:
            self._pending = ("remote", id(self))


class NamedDefault:
    def __init__(self, *, pending: dict[str, str] = DEFAULT_PENDING) -> None:
        self._lock = threading.Lock()
        self._pending = pending
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"


class Mirrored:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def copy(self) -> "Mirrored":
        other = self.__class__.__new__(self.__class__)
        other._lock = threading.Lock()
        return other


class Copied:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._pending: dict[str, str] = {}
        threading.Thread(target=self.finish).start()

    def reserve(self) -> None:
        if getattr(self, "_pending", None) is None:
            self._pending = {}

    def finish(self) -> None:
        with self._lock:
            self._pending["k"] = "done"

    def copy(self) -> "Copied":
        other = Copied.__new__(Copied)
        other._lock = threading.Lock()
        return other
"#;

#[test]
fn a_lazy_initialization_past_a_nameless_base_or_of_a_value_kept_from_none_is_not_reported() {
    let p = Project::new("eff117_held_given");
    p.write("pkg/__init__.py", "")
        .write("pkg/given.py", HELD_GIVEN)
        .write("pkg/aliases.py", "MaybeQueued = dict[str, str] | None\n")
        .write("pkg/maybe.py", MAY_HOLD_NONE);
    let diags = diagnostics(&p, SELECT);
    let write = |class: &str, method: &str| {
        d(
            "pkg/maybe.py",
            line_along(
                MAY_HOLD_NONE,
                &[
                    &format!("class {class}"),
                    &format!("def {method}"),
                    "self._pending = ",
                ],
            ),
            &format!("{class}.{method}"),
            "self._pending->self._lock",
        )
    };
    let mut expected = vec![
        write("AbstractReset", "reserve"),
        write("Aliased", "reserve"),
        write("ImplicitOptional", "reserve"),
        write("Flagged", "reserve"),
        write("Loaded", "reserve"),
        write("Replaced", "reserve"),
        write("Replaced", "replace"),
        write("ImportedAlias", "reserve"),
        write("Keyed", "reserve"),
        write("Labeled", "reserve"),
        write("Structural", "reserve"),
        write("NamedDefault", "reserve"),
        write("Mirrored", "reserve"),
        write("Copied", "reserve"),
    ];
    expected.sort();
    assert_eq!(found(&diags), expected, "{diags:#?}");
}

/// A lock and a set a helper also stores through a receiver of no class (`target._jobs = ...`):
/// a read of the attribute may then hold that store's value, and holds what `__init__` stores on
/// every other path. The write without the lock is still reported.
const OPEN_STATE: &str = r#"import threading


class Supervisor:
    def __init__(self):
        self._lock = threading.Lock()
        self._jobs = set()
        threading.Thread(target=self._service).start()

    def enqueue(self, job):
        with self._lock:
            self._jobs.add(job)

    def _service(self):
        self._jobs.difference_update({1})
"#;

const OPEN_STATE_STORE: &str = r#"import threading


def install(target):
    target._jobs = set()
    target._lock = threading.Lock()
"#;

#[test]
fn state_and_a_lock_also_stored_through_an_untyped_receiver_are_read() {
    let p = Project::new("eff117_open_state");
    p.write("pkg/__init__.py", "")
        .write("pkg/app.py", OPEN_STATE)
        .write("pkg/install.py", OPEN_STATE_STORE);
    let diags = diagnostics(&p, SELECT);
    assert_eq!(
        found(&diags),
        vec![d(
            "pkg/app.py",
            line_of(OPEN_STATE, "self._jobs.difference_update"),
            "Supervisor._service",
            "self._jobs->self._lock"
        )],
        "{diags:#?}"
    );
}

/// A write under a timed `acquire()` whose result nothing tests, beside one that tests it: the
/// tested one guards the state, the other is reported.
const TIMED: &str = r#"import threading


class Stats:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read).start()

    def _read(self) -> None:
        if self._lock.acquire(timeout=1):
            self.received += 1
            self._lock.release()

    def reset(self) -> None:
        self._lock.acquire(timeout=1)
        self.received = 0
        self._lock.release()

    def tested(self) -> None:
        if not self._lock.acquire(blocking=False):
            return
        self.received = 0
        self._lock.release()
"#;

#[test]
fn a_timed_acquire_guards_a_write_only_where_it_succeeded() {
    let p = Project::new("eff117_timed");
    p.write("pkg/__init__.py", "").write("pkg/stats.py", TIMED);
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        [d(
            "pkg/stats.py",
            19,
            "Stats.reset",
            "self.received->self._lock"
        )]
    );
}

/// A lock heki does not know the type of, in a class with a `guarded-by` contract and in one
/// without.
const UNTYPED_LOCK: &str = r#"import threading


class Cache:
    def __init__(self, lock=None) -> None:
        self.lock = lock or threading.Lock()
        self.data: list[int] = []
        self.size = 0

    def start(self) -> None:
        threading.Thread(target=self._run).start()

    def _run(self) -> None:
        with self.lock:
            self.data = []
            self.size = 1

    def reset(self) -> None:
        with self.lock:
            self.size = 0

    def bare(self) -> None:
        self.size = 0

    def _take(self) -> None:
        self.lock.acquire()

    def after(self) -> None:
        self._take()
        self.size = 0
        self.lock.release()
        self.size = 0


class Stats:
    def __init__(self, lock=None) -> None:
        self.lock = lock or threading.Lock()
        self.received = 0

    def start(self) -> None:
        threading.Thread(target=self._read).start()

    def _read(self) -> None:
        with self.lock:
            self.received = 1

    def reset(self) -> None:
        self.received = 0
"#;

/// The attribute a contract names is a lock at the locked write and at the other one alike, and
/// that says nothing of an attribute of the same name in another class.
#[test]
fn a_lock_a_contract_names_is_one_in_its_class_only() {
    let p = Project::new("eff117_untyped_lock");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[[tool.heki.write-owners]]\nname = \"data\"\ntargets = [\"pkg.stats.Cache.data\"]\nguarded-by = \"pkg.stats.Cache.lock\"\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/stats.py", UNTYPED_LOCK);
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        [
            d("pkg/stats.py", 23, "Cache.bare", "self.size->self.lock"),
            d("pkg/stats.py", 32, "Cache.after", "self.size->self.lock"),
        ]
    );
}

/// A write in a `finally`, whose body runs once per way out of the `try`, and one under a lock of
/// a class the configuration declares.
const DRAIN: &str = r#"import threading

import vendor.locks


class Drain:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._gate = vendor.locks.Gate()
        self.left = 0
        self.passed = 0

    def start(self) -> None:
        threading.Thread(target=self._run).start()

    def _run(self) -> None:
        try:
            if self.left:
                return
            print("run")
        finally:
            with self._lock:
                self.left = 1
        self._gate.acquire(5)
        self.passed = 1
        self._gate.release()

    def reset(self) -> None:
        self.left = 0
        self.passed = 0
"#;

#[test]
fn a_write_in_a_finally_and_one_under_a_declared_lock_are_guarded() {
    let p = Project::new("eff117_drain");
    p.write(
        "pyproject.toml",
        "[project]\nname = \"pkg\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"vendor.locks.Gate\"\nsync-lock-or-tx = true\n",
    )
    .write("pkg/__init__.py", "")
    .write("pkg/stats.py", DRAIN);
    assert_eq!(
        found(&diagnostics(&p, SELECT)),
        [
            d("pkg/stats.py", 29, "Drain.reset", "self.left->self._lock"),
            d("pkg/stats.py", 30, "Drain.reset", "self.passed->self._gate"),
        ]
    );
}
