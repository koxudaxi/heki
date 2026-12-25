//! What the calls of tests say about the code outside the test modules, in each kind of
//! contract whose list names the tests, end to end through the real binary.

mod common;

use common::Project;

const ORDERS: &str = "\
class Order:
    def __init__(self) -> None:
        self.status = \"open\"
        self.total = 0

    def settle(self) -> None:
        self.total = 0

    def refresh(self) -> None:
        self.total = 1


";

/// The changed `set_status` and `Desk` of an owner's own file, whose lines start after [`ORDERS`].
const DESK: &str = "\
def set_status(order: Order, status: str) -> None:
    order.status = status


class Lifecycle:
    def cancel(self, order: Order) -> None:
        set_status(order, \"cancelled\")
";
const CLOSE: &str = "

class Desk:
    def close(self, orders: list[Order]) -> None:
        for order in orders:
            set_status(order, \"closed\")
";
const TEST_CLOSE: &str = "\
from shop.orders import Desk, Order


def test_close() -> None:
    order = Order()
    Desk().close([order])
    assert order.status == \"closed\"
";

const WRITES: &str = "\
[[write-owners]]
name = \"status\"
targets = [\"shop.orders.Order.status\"]
allowed-writers = [\"shop.orders.Lifecycle.*\", \"<tests>\"]
";

/// A project with `contract`, the module `shop.orders` made of [`ORDERS`] and `code`, and the
/// module `tests.test_desk`, which `tests` is.
fn shop(name: &str, contract: &str, code: &str, tests: &str) -> Project {
    let p = Project::new(name);
    p.write("heki.toml", contract)
        .write("shop/__init__.py", "")
        .write("shop/orders.py", &format!("{ORDERS}{code}"));
    if !tests.is_empty() {
        p.write("tests/__init__.py", "")
            .write("tests/test_desk.py", tests);
    }
    p
}

/// The reports of the contracts, one line each.
fn found(p: &Project) -> Vec<String> {
    let rules = "MUT201,MUT203,MUT204,MUT205,MUT206,MUT207,MUT208,EFF201";
    let (code, out, err) = p.check(&["--select", rules, "--output-format", "concise"]);
    assert!(code == 0 || code == 1, "{out}{err}");
    out.lines().map(str::to_owned).collect()
}

/// The file, the line, and the rule of each report of `p`.
fn places(p: &Project) -> Vec<String> {
    let place = |report: &String| {
        let mut parts = report.splitn(4, ':');
        let (file, line) = (parts.next().unwrap(), parts.next().unwrap());
        let rule = parts.nth(1).unwrap().trim_start();
        format!("{file}:{line} {}", &rule[..6])
    };
    found(p).iter().map(place).collect()
}

/// The reports of `code` under `contract` are `expected`, and none changes with `tests`.
#[track_caller]
fn judged_without_the_tests(
    name: &str,
    (contract, code, tests): (&str, &str, &str),
    expected: &[&str],
) {
    let alone = shop(&format!("{name}_alone"), contract, code, "");
    assert_eq!(places(&alone), expected, "without the tests\n{contract}");
    let tested = shop(name, contract, code, tests);
    assert_eq!(found(&tested), found(&alone), "{contract}{code}{tests}");
}

#[test]
fn a_test_does_not_hide_the_production_caller_outside_the_owners() {
    let code = format!("{DESK}{CLOSE}");
    let expected = "shop/orders.py:14:5: MUT201 [error, heuristic] `set_status` writes \
        `shop.orders.Order.status` (by attribute) outside the write owners of `status`: called from \
        `shop.orders.Desk.close` (line 25), which is not an owner";
    for (i, tests) in ["<tests>", "tests.*", "tests.test_desk.test_close"]
        .into_iter()
        .enumerate()
    {
        let contract = WRITES.replace("<tests>", tests);
        let p = shop(
            &format!("test_callers_desk_{i}"),
            &contract,
            &code,
            TEST_CLOSE,
        );
        assert_eq!(found(&p), [expected], "{tests}");
    }
}

#[test]
fn writes_only_tests_reach_are_judged_without_them() {
    let code = "\
def reopen(order: Order) -> None:
    order.status = \"open\"


def _archive(order: Order) -> None:
    order.status = \"archived\"


def _purge(order: Order, left: int) -> None:
    order.status = \"purged\"
    if left:
        _purge(order, left - 1)


def _hidden(order: Order) -> None:
    _hide(order)


def _hide(order: Order) -> None:
    order.status = \"hidden\"


def stages(order: Order):
    order.status = \"first\"
    yield order


def tag(order):
    order.status = \"tagged\"


def clear(order: Order, name: str) -> None:
    setattr(order, name, None)
";
    let tests = "\
from shop.orders import Order, _archive, _hidden, _purge, clear, reopen, stages, tag


def started(order: Order):
    return stages(order)


def test_all() -> None:
    order = Order()
    reopen(order)
    _archive(order)
    _purge(order, 2)
    _hidden(order)
    list(started(order))
    tag(order)
    clear(order, \"status\")
";
    let contract = format!("{WRITES}unresolved = \"report\"\n");
    judged_without_the_tests(
        "test_callers_writes",
        (&contract, code, tests),
        &[
            "shop/orders.py:14 MUT201",
            "shop/orders.py:18 MUT201",
            "shop/orders.py:22 MUT201",
            "shop/orders.py:28 MUT201",
            "shop/orders.py:36 MUT201",
            "shop/orders.py:41 MUT205",
            "shop/orders.py:45 MUT205",
        ],
    );
}

#[test]
fn names_outside_the_project_only_tests_reach_are_judged_without_them() {
    let code = "\
import os


def _enter(stage: str) -> None:
    os.environ[\"STAGE\"] = stage


def _stage() -> str | None:
    return os.environ.get(\"STAGE\")
";
    let tests = "\
from shop.orders import _enter, _stage


def test_stage() -> None:
    _enter(\"new\")
    assert _stage() == \"new\"
";
    let contract = "\
[[write-owners]]
targets = [\"os.environ\"]
allowed-writers = [\"shop.settings.*\", \"<tests>\"]

[[read-owners]]
targets = [\"os.environ\"]
allowed-readers = [\"shop.settings.*\", \"<tests>\"]
";
    judged_without_the_tests(
        "test_callers_outside_names",
        (contract, code, tests),
        &[
            "shop/orders.py:17 MUT201",
            "shop/orders.py:17 MUT203",
            "shop/orders.py:21 MUT203",
        ],
    );
}

#[test]
fn reads_and_calls_only_tests_reach_are_judged_without_them() {
    let code = "\
def label(order: Order) -> str:
    return order.status


def _label(order: Order) -> str:
    return order.status


def pay(order: Order) -> None:
    order.settle()


def _pay(order: Order) -> None:
    order.settle()
";
    let tests = "\
from shop.orders import Order, _label, _pay, label, pay


def test_all() -> None:
    order = Order()
    pay(order)
    _pay(order)
    assert label(order) == _label(order)
";
    let contract = "\
[[read-owners]]
name = \"status\"
targets = [\"shop.orders.Order.status\"]
allowed-readers = [\"<tests>\"]

[[call-owners]]
name = \"settling\"
targets = [\"shop.orders.Order.settle\"]
allowed-callers = [\"<tests>\"]
";
    judged_without_the_tests(
        "test_callers_reads_calls",
        (contract, code, tests),
        &[
            "shop/orders.py:14 MUT203",
            "shop/orders.py:18 MUT203",
            "shop/orders.py:22 MUT204",
            "shop/orders.py:26 MUT204",
        ],
    );
}

/// The changes of `Order.status` are announced by `Order.refresh`.
const ANNOUNCED: &str = "\
[[invalidation]]
name = \"totals\"
targets = [\"shop.orders.Order.status\"]
invalidators = [\"shop.orders.Order.refresh\"]
allowed-writers = [\"<tests>\"]
";
const REOPEN: &str = "\
def reopen(order: Order) -> None:
    order.status = \"open\"
";

#[test]
fn no_test_announces_a_change_of_production_code() {
    let builds = "\
from shop.orders import Order, reopen


def test_reopen() -> None:
    order = Order()
    reopen(order)
";
    let announces = "\
from shop.orders import Order, reopen


def test_reopen(order: Order) -> None:
    reopen(order)
    order.refresh()
";
    let exempt = "\
from shop.orders import Order, reopen


def test_reopen(order: Order) -> None:
    reopen(order)
";
    for (name, tests) in [
        ("builds", builds),
        ("announces", announces),
        ("exempt", exempt),
    ] {
        judged_without_the_tests(
            &format!("test_callers_{name}"),
            (ANNOUNCED, REOPEN, tests),
            &["shop/orders.py:14 MUT208"],
        );
    }
}

/// A production caller that announces the change still does with a test beside it, and one that
/// does not is not hidden by the test.
#[test]
fn production_callers_announce_with_a_test_beside_them() {
    let caller = |announce: &str| {
        format!("{REOPEN}\n\ndef resume(order: Order) -> None:\n    reopen(order)\n{announce}")
    };
    let tests = "\
from shop.orders import Order, reopen


def test_reopen() -> None:
    order = Order()
    reopen(order)
";
    let announced = caller("    order.refresh()\n");
    judged_without_the_tests(
        "test_callers_announced",
        (ANNOUNCED, &announced, tests),
        &[],
    );
    judged_without_the_tests(
        "test_callers_unannounced",
        (ANNOUNCED, &caller(""), tests),
        &["shop/orders.py:14 MUT208"],
    );
}

/// A boundary searches from its scopes down, so who calls a function of one never mattered.
#[test]
fn a_boundary_reports_its_scopes_whoever_calls_them() {
    let contract = "\
[[effect-boundaries]]
name = \"orders-keep-status\"
scopes = [{ modules = [\"shop.*\", \"tests.*\"], exclude = [\"<tests>\", { methods = \"__init__\" }] }]
forbid-writes = [\"shop.orders.Order.status\"]
";
    let tests = "\
from shop.orders import Order, reopen


def test_reopen() -> None:
    order = Order()
    reopen(order)
    order.status = \"done\"
";
    judged_without_the_tests(
        "test_callers_boundary",
        (contract, REOPEN, tests),
        &["shop/orders.py:14 EFF201"],
    );
}

/// The tests' own accesses, those of the helpers in their modules, and those of a production
/// function whose callers outside the tests are all allowed.
#[test]
fn what_the_tests_do_themselves_stays_allowed() {
    let tests = "\
from shop.orders import Lifecycle, Order, set_status
from tests.helpers import _mark, mark


def test_cancel() -> None:
    order = Order()
    order.status = \"packed\"
    set_status(order, \"sent\")
    Lifecycle().cancel(order)
    mark(order)
    _mark(order)
";
    let helpers = "\
from shop.orders import Order


def mark(order: Order) -> None:
    order.status = \"marked\"


def _mark(order: Order) -> None:
    order.status = \"marked\"
";
    let contract = format!("{WRITES}unresolved = \"report\"\nunused-allowances = \"error\"\n");
    let p = shop("test_callers_own", &contract, DESK, tests);
    p.write("tests/helpers.py", helpers);
    assert_eq!(found(&p), [""; 0]);
}

/// Code outside the test modules that only tests may use is declared by its name.
#[test]
fn a_module_made_for_tests_is_allowed_by_its_name() {
    let testing = "\
from shop.orders import Order


def send(order: Order) -> None:
    order.status = \"sent\"
";
    let tests = "\
from shop.orders import Order
from shop.testing import send


def test_sent() -> None:
    order = Order()
    send(order)
";
    let p = shop("test_callers_testing", WRITES, DESK, tests);
    p.write("shop/testing.py", testing);
    assert_eq!(places(&p), ["shop/testing.py:5 MUT201"]);
    p.write(
        "heki.toml",
        &WRITES.replace("\"<tests>\"", "\"<tests>\", \"shop.testing\""),
    );
    assert_eq!(found(&p), [""; 0]);
}

/// A test the contract does not allow is a caller like any other: the report names it, or is at
/// its call of a private helper.
#[test]
fn a_test_inside_the_wall_is_named() {
    let code =
        format!("{DESK}\n\ndef _archive(order: Order) -> None:\n    order.status = \"old\"\n");
    let tests = "\
from shop.orders import Order, _archive, set_status


def test_sent(order: Order) -> None:
    set_status(order, \"sent\")


def test_archive(order: Order) -> None:
    _archive(order)
";
    let owners = WRITES.replace(", \"<tests>\"", "");
    let p = shop("test_callers_wall", &owners, &code, tests);
    assert_eq!(
        places(&p),
        ["shop/orders.py:14 MUT201", "tests/test_desk.py:9 MUT201"]
    );
    assert!(found(&p)[0].contains("called from `tests.test_desk.test_sent` (line 5)"));
    let (allowed, rest) = WRITES.rsplit_once("allowed-writers").unwrap();
    assert!(rest.contains("<tests>"));
    let forbidden = format!("{allowed}forbidden-writers = [\"<tests>\"]\n");
    let p = shop("test_callers_forbidden", &forbidden, &code, tests);
    assert_eq!(places(&p), ["tests/test_desk.py:9 MUT201"]);
}

/// `<tests>` allowed an access when a report names the test without the entry, and none when the
/// function the test calls is reported either way.
#[test]
fn an_allowance_that_changes_no_report_is_unused() {
    let contract = format!("{WRITES}unused-allowances = \"error\"\n");
    let reopen = "\
def reopen(order: Order) -> None:
    order.status = \"open\"


class Lifecycle:
    def cancel(self, order: Order) -> None:
        order.status = \"cancelled\"
";
    let unused = |name: &str, code: &str, call: &str| {
        let called = call.split('(').next().unwrap();
        let tests = format!(
            "from shop.orders import Order, {called}\n\n\ndef test_it(order: Order) -> None:\n    {call}\n"
        );
        let (_, _, err) = shop(name, &contract, code, &tests).heki(&["check"]);
        let reported = |l: &str| {
            l.contains("`<tests>`") && l.ends_with("allowed no access in the analyzed files")
        };
        err.lines().any(reported)
    };
    assert!(!unused(
        "test_callers_used",
        DESK,
        "set_status(order, \"old\")"
    ));
    assert!(unused("test_callers_unused", reopen, "reopen(order)"));
    let private = reopen.replace("reopen", "_reopen");
    assert!(!unused("test_callers_private", &private, "_reopen(order)"));
}

/// Contracts on the writes and reads of `Order.status` and the calls of `Order.settle`, whose
/// lists hold `allowed`.
fn owned_by(allowed: &str) -> String {
    let status = "targets = [\"shop.orders.Order.status\"]";
    let settle = "targets = [\"shop.orders.Order.settle\"]";
    format!(
        "[[write-owners]]\n{status}\nallowed-writers = [{allowed}]\n\n\
         [[read-owners]]\n{status}\nallowed-readers = [{allowed}]\n\n\
         [[call-owners]]\n{settle}\nallowed-callers = [{allowed}]\n"
    )
}

/// Code that writes and reads `Order.status` and calls `Order.settle`, in lines 14 to 16.
const HANDLE: &str = "\
def handle(order: Order) -> None:
    order.status = \"handled\"
    print(order.status)
    order.settle()


class Lifecycle:
    def run(self, order: Order) -> None:
        handle(order)


class Desk:
    def run(self, order: Order) -> None:
        handle(order)
";

/// A helper of the tests that the list does not name stands between the test it names and the
/// production caller outside the owners.
#[test]
fn a_test_behind_a_helper_does_not_hide_the_production_caller() {
    let tests = "\
from shop.orders import Desk, Order


def run(order: Order) -> None:
    Desk().run(order)


def test_run() -> None:
    run(Order())
";
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"tests.test_desk.test_run\"");
    judged_without_the_tests(
        "test_callers_behind_helper",
        (&contract, HANDLE, tests),
        &[
            "shop/orders.py:14 MUT201",
            "shop/orders.py:15 MUT203",
            "shop/orders.py:16 MUT204",
        ],
    );
}

/// The test that iterates a generator runs its code, not the helper that hands it on.
#[test]
fn a_test_outside_the_list_is_named_where_it_iterates_a_production_generator() {
    let code = HANDLE
        .replace("order.settle()\n", "order.settle()\n    yield order\n")
        .replace("        handle(order)", "        list(handle(order))")
        .replace("-> None:\n    order.status", ":\n    order.status");
    let code = code.split("\n\nclass Desk").next().unwrap().to_owned() + "\n";
    let tests = "\
from shop.orders import Order, handle


def started(order: Order):
    return handle(order)


def test_run(order: Order) -> None:
    for _ in started(order):
        pass
";
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"tests.test_desk.started\"");
    let p = shop("test_callers_iterates", &contract, &code, tests);
    let reports = found(&p);
    assert_eq!(reports.len(), 3, "{reports:#?}");
    for report in &reports {
        let named = "called from `tests.test_desk.test_run` (line 9), which is not an owner";
        assert!(
            report.starts_with("shop/orders.py:") && report.ends_with(named),
            "{report}"
        );
    }
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"<tests>\"");
    judged_without_the_tests(
        "test_callers_iterates_allowed",
        (&contract, &code, tests),
        &[],
    );
}

/// A test calling a method through a protocol leaves its accesses with the method, which the
/// production callers answer for.
#[test]
fn a_test_calling_through_a_protocol_adds_no_report_to_the_implementation() {
    let code = "\
from typing import Protocol


class Store(Protocol):
    def _store(self, order: Order) -> None: ...


class Shelf:
    def _store(self, order: Order) -> None:
        print(order.status)
        order.settle()


class Lifecycle:
    def run(self, shelf: Shelf, order: Order) -> None:
        shelf._store(order)
";
    let tests = "\
from shop.orders import Order, Store


def test_store(store: Store, order: Order) -> None:
    store._store(order)
";
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"<tests>\"");
    judged_without_the_tests("test_callers_protocol", (&contract, code, tests), &[]);
}

/// A call in the body of a class of a test module is made by the class. A list naming the class
/// allows it, one naming the module body only does not.
#[test]
fn a_class_body_of_a_test_module_allows_nothing_in_production_code() {
    let code = "\
def change(order):
    order.status = \"changed\"
    print(order.status)
    order.settle()
";
    let tests = "\
from shop.orders import Order, change


class TestOne:
    change(Order())
";
    let naming = |allowed: &str| {
        let contract = owned_by(&format!("\"shop.orders.Lifecycle.*\", \"{allowed}\""));
        contract.replace("]\n\n", "]\nunresolved = \"report\"\n\n") + "unresolved = \"report\"\n"
    };
    let program = [
        "shop/orders.py:14 MUT205",
        "shop/orders.py:15 MUT206",
        "shop/orders.py:16 MUT207",
    ];
    for (i, allowed) in ["tests.test_desk.TestOne", "<tests>"].iter().enumerate() {
        let name = format!("test_callers_class_body_{i}");
        judged_without_the_tests(&name, (&naming(allowed), code, tests), &program);
    }
    let contract = naming("tests.test_desk.<module>");
    let p = shop("test_callers_class_beside_module", &contract, code, tests);
    let class = ["tests/test_desk.py:5 MUT201"];
    assert_eq!(places(&p), [&program[..], &class].concat(), "{contract}");
}

/// A test above a helper of the tests announces nothing for a production writer that calls itself.
#[test]
fn a_test_behind_a_helper_announces_no_change_of_production_code() {
    let code = "\
def purge(order: Order, left: int) -> None:
    order.status = \"purged\"
    if left:
        purge(order, left - 1)
";
    let tests = "\
from shop.orders import Order, purge


def purged(order: Order) -> None:
    purge(order, 1)


def test_purge(order: Order) -> None:
    purged(order)
    order.refresh()
";
    let contract = ANNOUNCED.replace("allowed-writers = [\"<tests>\"]\n", "");
    judged_without_the_tests(
        "test_callers_recursive_writer",
        (&contract, code, tests),
        &["shop/orders.py:14 MUT208"],
    );
}

/// A test that holds the lock proves nothing about the production code it calls, whether the
/// list names the test or there is none.
#[test]
fn a_test_holding_the_lock_holds_it_for_no_production_code() {
    let code = "\
import threading

LOCK = threading.Lock()


def _drop(order: Order) -> None:
    order.status = \"dropped\"


def _peek(order: Order) -> str:
    return order.status


class Cache:
    def __init__(self) -> None:
        self._lock = threading.Lock()
        self.entries: dict[str, int] = {}

    def _forget(self, key: str) -> None:
        self.entries.pop(key, None)
";
    let tests = "\
from shop.orders import LOCK, Cache, Order, _drop, _peek


def test_drop(order: Order) -> None:
    with LOCK:
        _drop(order)
        assert _peek(order) == \"dropped\"


def test_forget(cache: Cache) -> None:
    with cache._lock:
        cache._forget(\"a\")
";
    let contract = "\
[[write-owners]]
targets = [\"shop.orders.Order.status\"]
guarded-by = \"shop.orders.LOCK\"

[[read-owners]]
targets = [\"shop.orders.Order.status\"]
guarded-by = \"shop.orders.LOCK\"

[[write-owners]]
targets = [\"shop.orders.Cache.entries\"]
guarded-by = \"shop.orders.Cache._lock\"
";
    let listed = contract
        .replacen(
            "LOCK\"\n\n[[read",
            "LOCK\"\nallowed-writers = [\"<tests>\"]\n\n[[read",
            1,
        )
        .replacen(
            "LOCK\"\n\n[[write",
            "LOCK\"\nallowed-readers = [\"<tests>\"]\n\n[[write",
            1,
        );
    assert_eq!(listed.matches("<tests>").count(), 2);
    for (name, contract) in [("lock", contract), ("lock_listed", listed.as_str())] {
        judged_without_the_tests(
            &format!("test_callers_{name}"),
            (contract, code, tests),
            &[
                "shop/orders.py:19 MUT201",
                "shop/orders.py:23 MUT203",
                "shop/orders.py:32 MUT201",
            ],
        );
    }
}

/// The helper of the tests that iterates a private generator runs its code, and the generator
/// answers for it all the same.
#[test]
fn a_private_generator_a_test_helper_iterates_is_judged_itself() {
    let code = "\
def _stages(order: Order):
    order.status = \"first\"
    print(order.status)
    order.settle()
    yield order
";
    let tests = "\
from shop.orders import Order, _stages


def drain(items) -> None:
    for _ in items:
        pass


def test_stages(order: Order) -> None:
    drain(_stages(order))
";
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"tests.test_desk.drain\"");
    judged_without_the_tests(
        "test_callers_drained",
        (&contract, code, tests),
        &[
            "shop/orders.py:14 MUT201",
            "shop/orders.py:15 MUT203",
            "shop/orders.py:16 MUT204",
        ],
    );
}

/// A function handed on as a value has callers heki does not see. What a test hands on, it has
/// in the tests only: its owner stays its one caller, and the lock stays held at each call.
#[test]
fn a_function_a_test_hands_on_has_no_unseen_caller_in_the_program() {
    let code = "\
import threading

LOCK = threading.Lock()


class Ledger:
    rows = 0


class Lifecycle:
    def run(self, order: Order, ledger: Ledger) -> None:
        _apply(order)
        with LOCK:
            _count(ledger)


def _apply(order: Order) -> None:
    order.status = \"applied\"
    print(order.status)
    order.settle()


def _count(ledger: Ledger) -> None:
    ledger.rows = 1
";
    let tests = "\
import inspect

from shop.orders import _apply, _count


def test_sources() -> None:
    assert inspect.getsource(_apply)
    assert inspect.getsource(_count)
";
    let contract = owned_by("\"shop.orders.Lifecycle.*\", \"<tests>\"")
        .replace("]\n\n", "]\nunresolved = \"report\"\n\n")
        + "unresolved = \"report\"\n\n[[write-owners]]\ntargets = [\"shop.orders.Ledger.rows\"]\nguarded-by = \"shop.orders.LOCK\"\n";
    judged_without_the_tests("test_callers_handed_on", (&contract, code, tests), &[]);
}

/// An entry that lets a test through a wall allowed its calls of private helpers.
#[test]
fn an_entry_that_allows_a_test_inside_the_wall_is_used() {
    let code = "\
import os


def _handle(order: Order) -> None:
    order.status = os.environ[\"STATUS\"]
    print(order.status)
    order.settle()


def _enter(stage: str) -> None:
    os.environ[\"STATUS\"] = stage
";
    let tests = "\
from shop.orders import Order, _enter, _handle


def test_one(order: Order) -> None:
    _enter(\"new\")
    _handle(order)
";
    let wall = |section: &str, target: &str, who: &str| {
        format!(
            "[[{section}]]\ntargets = [\"{target}\"]\nforbidden-{who} = [\"tests.test_desk.*\"]\n\
             allowed-{who} = [\"tests.test_desk.test_one\"]\nunused-allowances = \"error\"\n\n"
        )
    };
    for (section, target, who) in [
        ("write-owners", "shop.orders.Order.status", "writers"),
        ("write-owners", "os.environ", "writers"),
        ("read-owners", "shop.orders.Order.status", "readers"),
        ("read-owners", "os.environ", "readers"),
        ("call-owners", "shop.orders.Order.settle", "callers"),
    ] {
        let contract = wall(section, target, who);
        let name = format!("test_callers_entry_{section}_{}", target.len());
        let p = shop(&name, &contract, code, tests);
        let (exit, out, err) = p.heki(&["check"]);
        assert_eq!(exit, 0, "{contract}{out}{err}");
        assert!(!err.contains("allowed no access"), "{contract}{err}");
        let entry = format!("allowed-{who} = [\"tests.test_desk.test_one\"]\n");
        p.write(
            "heki.toml",
            &contract
                .replace(&entry, "")
                .replace("unused-allowances = \"error\"\n", ""),
        );
        let named = places(&p);
        let of_test = |place: &String| place.starts_with("tests/test_desk.py");
        assert!(
            !named.is_empty() && named.iter().all(of_test),
            "{contract}{named:?}"
        );
    }
}

/// A choice by a number a seed draws.
struct Draw(u64);

impl Draw {
    fn below(&mut self, n: usize) -> usize {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as usize % n
    }

    fn one<'t>(&mut self, of: &[&'t str]) -> &'t str {
        of[self.below(of.len())]
    }

    /// A statement running `call`, which iterates it or hands it back, holding the lock or not.
    fn statement(&mut self, call: &str, lock: &str) -> String {
        let run = self.one(&["CALL", "CALL", "list(CALL)", "for _ in CALL: pass"]);
        let within = self.one(&["RUN", "RUN", "RUN", "with LOCK: RUN", "return CALL"]);
        let run = if run.starts_with("for") { run } else { within };
        run.replace("RUN", "CALL")
            .replace("CALL", call)
            .replace("LOCK", lock)
    }
}

const ITEM: &str = "\
import threading
from typing import Protocol

LOCK = threading.Lock()


class Item:
    def __init__(self) -> None:
        self.state# = 0

    def settle#(self) -> None: ...

    def refresh#(self) -> None: ...


class Port(Protocol):
    def store#(self, item: Item) -> None: ...


class Owner:
    def own#(self, item: Item) -> None:
        item.state# = 1
        CALL


class Shelf:
    def store#(self, item: Item) -> None:
        item.state# = 2
        CALL
";

/// The functions of a drawn module, methods first, as a call from another module names them.
const FUNCTIONS: [&str; 7] = [
    "Owner().own#",
    "Shelf().store#",
    "f0",
    "_f1",
    "f2",
    "_f3",
    "_f4",
];

/// The module `shop.m{n}`, whose functions touch an item and call each other.
fn drawn_module(draw: &mut Draw, n: usize) -> String {
    let mut code = ITEM.to_owned();
    while code.contains("CALL") {
        let call = format!("{}(item)", draw.one(&FUNCTIONS[2..]));
        code = code.replacen(
            "CALL",
            &draw.statement(&call, "LOCK").replace("return ", ""),
            1,
        );
    }
    for name in &FUNCTIONS[2..] {
        let item = draw.one(&["item: Item", "item: Item", "item: Item", "item"]);
        code += &format!("\n\ndef {name}({item}):\n");
        for _ in 0..=draw.below(2) {
            let touch = draw.one(&[
                "item.state# = 3",
                "print(item.state#)",
                "item.settle#()",
                "setattr(item, \"state#\", 4)",
            ]);
            code += &format!("    {touch}\n");
        }
        if draw.below(3) == 0 {
            code += "    yield item\n";
        } else if draw.below(2) == 0 {
            let call = format!("{}(item)", draw.one(&FUNCTIONS));
            code += &format!("    {}\n", draw.statement(&call, "LOCK"));
        }
    }
    code.replace('#', &n.to_string())
}

/// The tests of [`drawn_module`], which reach its functions through a helper, a protocol, a
/// class body, and as values.
fn drawn_tests(draw: &mut Draw, n: usize) -> String {
    let mut code = "\
import shop.m# as m


def drain(items):
    for _ in items:
        pass


class TestBody:
    held = m.Item()
    m.CALLED(held)
"
    .replace("CALLED", draw.one(&FUNCTIONS));
    for name in ["_help", "test_one", "test_two", "test_three"] {
        code += &format!("\n\ndef {name}(item: m.Item, port: m.Port):\n");
        for _ in 0..=draw.below(3) {
            let call = match draw.below(8) {
                0 => "_help(item, port)".to_owned(),
                1 => "port.store#(item)".to_owned(),
                2 => format!("drain(m.{}(item))", draw.one(&FUNCTIONS)),
                3 => format!("print(m.{})", draw.one(&FUNCTIONS[2..])),
                _ => format!("m.{}(item)", draw.one(&FUNCTIONS)),
            };
            code += &format!(
                "    {}\n",
                draw.statement(&call, "m.LOCK").replace("return ", "")
            );
            code += draw.one(&["", "", "    item.refresh#()\n"]);
        }
    }
    code.replace('#', &n.to_string())
}

/// A contract of each kind for the item of `shop.m{n}`, whose lists name `tests`.
fn drawn_contracts(draw: &mut Draw, n: usize, tests: &str) -> String {
    let mut contracts = String::new();
    for (kind, who, target) in [
        ("write", "writers", "state#"),
        ("read", "readers", "state#"),
        ("call", "callers", "settle#"),
    ] {
        let forbidden = format!("forbidden-{who} = [\"shop.m#.*\"]\n");
        let lock = "guarded-by = \"shop.m#.LOCK\"\n";
        let mut more = vec!["", "", "attribution = \"lexical\"\n", &forbidden];
        if kind != "call" {
            more.extend([lock, lock]);
        }
        let unresolved = draw.one(&["report", "unique", "ignore"]);
        contracts += &format!(
            "[[{kind}-owners]]\nname = \"{kind}-#\"\ntargets = [\"shop.m#.Item.{target}\"]\nallowed-{who} = [\"shop.m#.Owner.*\", \"{tests}\"]\n{}unresolved = \"{unresolved}\"\n\n",
            draw.one(&more)
        );
    }
    contracts += &format!(
        "[[invalidation]]\nname = \"changes-#\"\ntargets = [\"shop.m#.Item.state#\"]\ninvalidators = [\"shop.m#.Item.refresh#\"]\nallowed-writers = [\"shop.m#.Owner.*\", \"{tests}\"]\n\n"
    );
    contracts.replace('#', &n.to_string())
}

/// The program is reported as it is without its tests, whatever a contract asks and whichever
/// way the tests reach it. A list naming some of the tests adds what the others do.
#[test]
fn drawn_code_has_the_same_reports_with_and_without_its_tests() {
    let mut reported = String::new();
    for seed in 1..=4 {
        reported += &drawn_reports(seed).join("\n");
    }
    for rule in [
        "MUT201", "MUT203", "MUT204", "MUT205", "MUT206", "MUT207", "MUT208",
    ] {
        assert!(reported.matches(rule).count() > 20, "{rule}\n{reported}");
    }
}

/// The reports of the program drawn from `seed` without its tests, after comparing them with
/// those it has beside its tests.
fn drawn_reports(seed: u64) -> Vec<String> {
    let mut draw = Draw(seed);
    let [with, without] =
        ["with", "without"].map(|t| Project::new(&format!("callers_drawn_{seed}_{t}")));
    let mut contracts = String::new();
    for n in 0..60 {
        let module = drawn_module(&mut draw, n);
        for p in [&with, &without] {
            p.write(&format!("shop/m{n}.py"), &module);
        }
        with.write(&format!("tests/test_m{n}.py"), &drawn_tests(&mut draw, n));
        let some = format!("tests.test_m{n}.test_one");
        let named = if n % 4 == 3 { &*some } else { "<tests>" };
        contracts += &drawn_contracts(&mut draw, n, named);
    }
    for p in [&with, &without] {
        p.write("heki.toml", &contracts);
    }
    // The name of the list's test is of the project with tests only.
    let names_all = |report: &String| {
        let module = report.trim_start_matches("shop/m").split('.').next();
        module.unwrap().parse::<usize>().unwrap() % 4 != 3
    };
    let of_program = |p: &Project| {
        let mut reports = found(p);
        reports.retain(|report| report.starts_with("shop/"));
        reports
    };
    let (tested, alone) = (of_program(&with), of_program(&without));
    let lost: Vec<_> = (alone.iter()).filter(|r| !tested.contains(r)).collect();
    let added: Vec<_> = (tested.iter())
        .filter(|r| names_all(r) && !alone.contains(r))
        .collect();
    assert_eq!((lost, added), (Vec::new(), Vec::new()), "seed {seed}");
    alone
}
