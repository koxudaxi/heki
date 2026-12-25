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
