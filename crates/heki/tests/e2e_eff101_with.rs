//! `EFF101` follows the `__enter__` and `__exit__` a `with` statement runs, as it follows the
//! same methods called directly: the manager's blocking call is reported at the statement.

mod common;

use common::Project;
use serde_json::Value;

fn eff101(p: &Project) -> Vec<(u64, String)> {
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF101"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut out: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["qualname"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    out.sort();
    out
}

const MANAGER: &str = r#"import time


class Scope:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        time.sleep(1)


class Quiet:
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        return None
"#;

#[test]
fn with_statement_reports_the_blocking_exit_as_the_direct_call_does() {
    let p = Project::new("eff101_with");
    let source = format!(
        r#"{MANAGER}

async def direct():
    scope = Scope()
    scope.__exit__(None, None, None)


async def via_with():
    with Scope():
        pass


async def quiet():
    with Quiet():
        pass


def sync_with():
    with Scope():
        pass
"#
    );
    p.write("m.py", &source);
    let found = eff101(&p);
    let lines: Vec<u64> = found.iter().map(|(line, _)| *line).collect();
    let at = |needle: &str| (source.lines().position(|l| l.contains(needle)).unwrap() + 1) as u64;
    assert_eq!(
        lines,
        vec![at("scope.__exit__"), at("with Scope():")],
        "{found:?}"
    );
    assert_eq!(found[0].1, "direct");
    assert_eq!(found[1].1, "via_with");
}

#[test]
fn with_statement_reports_a_blocking_file_call_under_eff105_alone() {
    let p = Project::new("eff105_with");
    p.write(
        "m.py",
        r#"class Files:
    def __enter__(self):
        open("x").read()
        return self

    def __exit__(self, *exc):
        return None


async def via_with():
    with Files():
        pass
"#,
    );
    let (code, stdout, stderr) = p.check(&["--output-format", "json", "--select", "EFF105"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let found: Vec<_> = diags
        .iter()
        .map(|d| d["qualname"].as_str().unwrap())
        .collect();
    assert_eq!(found, ["via_with"], "{stdout}");
}

/// Calling a `contextmanager` generator only makes the manager: its body runs where the caller
/// enters it (a `with` over the call or over a name bound to it, `ExitStack.enter_context`,
/// `__enter__` called by hand, a list or tuple of managers, the manager as a decorator), reported
/// at the call. A manager the caller only returns, stores or hands to another call runs nothing
/// there. An `asynccontextmanager` body runs on the event loop and is
/// reported in its own function, entered or not.
#[test]
fn a_context_manager_generator_blocks_where_a_with_enters_it() {
    let p = Project::new("eff101_contextmanager");
    let source = r#"import sqlite3
import time
from contextlib import ExitStack, asynccontextmanager, contextmanager

KEPT = []


@contextmanager
def transaction(db: sqlite3.Connection):
    db.execute("BEGIN")
    with db:
        yield db


@asynccontextmanager
async def atransaction():
    time.sleep(1)
    yield


async def returned(db):
    return transaction(db)


async def entered(db):
    with transaction(db):
        pass


async def entered_as_name(db):
    with transaction(db) as tx:
        print(tx)


async def entered_later(db):
    tx = transaction(db)
    with tx:
        pass


async def stacked(db):
    with ExitStack() as stack:
        stack.enter_context(transaction(db))


async def entered_by_hand(db):
    tx = transaction(db)
    tx.__enter__()


async def entered_from_a_tuple(db):
    first, second = transaction(db), transaction(db)
    with first, second:
        pass


async def entered_from_a_list(dbs):
    managers = [transaction(db) for db in dbs]
    with ExitStack() as stack:
        for manager in managers:
            stack.enter_context(manager)


async def entered_from_a_dict(dbs):
    managers = {}
    for key, db in dbs.items():
        managers[key] = transaction(db)
    with ExitStack() as stack:
        enter = stack.enter_context
        for manager in managers.values():
            enter(manager)


async def decorating(db, rows):
    @transaction(db)
    def insert(row):
        print(row)

    for row in rows:
        insert(row)


class Holder:
    async def store(self, db):
        self.tx = transaction(db)


async def registered(db, registry):
    registry["tx"] = transaction(db)


async def kept(db):
    KEPT.append(transaction(db))


async def areturned():
    return atransaction()


async def aentered():
    async with atransaction():
        pass
"#;
    p.write("m.py", source);
    let at =
        |needle: &str| (source[..source.find(needle).unwrap()].matches('\n').count() + 1) as u64;
    let sleep_in_atransaction = at("async def atransaction") + 1;
    assert_eq!(
        eff101(&p),
        [
            (sleep_in_atransaction, "atransaction".to_owned()),
            (at("    with transaction(db):"), "entered".to_owned()),
            (
                at("with transaction(db) as tx:"),
                "entered_as_name".to_owned()
            ),
            (
                at("    tx = transaction(db)\n    with tx:"),
                "entered_later".to_owned()
            ),
            (at("stack.enter_context"), "stacked".to_owned()),
            (
                at("    tx = transaction(db)\n    tx.__enter__"),
                "entered_by_hand".to_owned()
            ),
            (at("first, second = "), "entered_from_a_tuple".to_owned()),
            (at("first, second = "), "entered_from_a_tuple".to_owned()),
            (
                at("managers = [transaction"),
                "entered_from_a_list".to_owned()
            ),
            (at("managers[key] = "), "entered_from_a_dict".to_owned()),
            (at("    @transaction(db)"), "decorating".to_owned()),
        ]
    );
}

/// A call runs the body of a `contextmanager` generator where the caller enters its manager, also
/// when the name has two definitions (the plain one runs its body at the call, unless both make
/// a manager), when the callee is one of several callables (`(slow if flag else
/// quiet.manager)()`, a fallback defined where an import fails), and for a generator handed to
/// the entered manager, whose body iterates it. Managers the caller only returns run nothing
/// there.
#[test]
fn a_context_manager_body_runs_where_any_of_its_callees_is_entered() {
    let p = Project::new("eff101_contextmanager_callees");
    let source = r#"import time
from contextlib import contextmanager

try:
    from vendored import transaction
except ImportError:

    @contextmanager
    def transaction():
        time.sleep(1)
        yield


@contextmanager
def make():
    time.sleep(1)
    yield


def make():
    time.sleep(1)


@contextmanager
def twice():
    time.sleep(1)
    yield


@contextmanager
def twice():
    time.sleep(1)
    yield


@contextmanager
def slow():
    time.sleep(1)
    yield


class Quiet:
    @contextmanager
    def manager(self):
        yield

    def pages(self):
        yield 2


quiet = Quiet()


def rows():
    time.sleep(1)
    yield 1


@contextmanager
def consuming(items):
    for _ in items:
        pass
    yield


async def redefined():
    make()


async def redefined_managers():
    twice()


async def either(flag):
    with (slow if flag else quiet.manager)():
        pass


async def either_returned(flag):
    return (slow if flag else quiet.manager)()


async def fallback():
    with transaction():
        pass


async def fallback_returned():
    return transaction()


async def consumed():
    with consuming(rows()):
        pass


async def consumed_returned():
    return consuming(rows())


async def either_iterated(flag):
    for _ in (rows if flag else quiet.pages)():
        pass
"#;
    p.write("m.py", source);
    let at =
        |needle: &str| (source[..source.find(needle).unwrap()].matches('\n').count() + 1) as u64;
    assert_eq!(
        eff101(&p),
        [
            (at("    make()"), "redefined".to_owned()),
            (at("    with (slow"), "either".to_owned()),
            (at("    with transaction()"), "fallback".to_owned()),
            (at("    with consuming(rows())"), "consumed".to_owned()),
            (at("    for _ in (rows"), "either_iterated".to_owned()),
        ]
    );
}

/// `with lock:` guards a few steps in memory as a rule, so only the explicit `acquire()` counts,
/// until the project declares the `with` form.
#[test]
fn entering_a_lock_counts_only_where_the_project_declares_it() {
    let p = Project::new("eff101_with_lock");
    let source = r#"import threading

lock = threading.Lock()
hits = {}


async def counts(key):
    with lock:
        hits[key] = hits.get(key, 0) + 1


async def acquires(key):
    lock.acquire()
    try:
        hits[key] = hits.get(key, 0) + 1
    finally:
        lock.release()
"#;
    p.write("m.py", source);
    let acquired = (13, "acquires".to_owned());
    assert_eq!(eff101(&p), std::slice::from_ref(&acquired));

    p.write(
        "heki.toml",
        "[[ecosystem]]\nsymbol = \"threading.Lock.__enter__\"\neffects = [\"blocking_sync\"]\n",
    );
    assert_eq!(eff101(&p), [(8, "counts".to_owned()), acquired]);
}
