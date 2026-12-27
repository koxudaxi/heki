//! A constant of a module that a statement of another module of the project binds again
//! (`work.OFFLINE = True`) leaves the branches on it open for an exact claim, end to end through
//! the tiers of the rules that claim what every run does. It adds no report and takes none away.

mod common;

use common::check_tiers;

/// `app/work.py` with `constants` at its top, called by the handlers of `app/web.py`, each line of
/// whose calls asks for the report `tier` names.
fn check(name: &str, constants: &str, tier: &str, others: &[(&str, &str)]) {
    let work = format!(
        r#"from time import sleep

{constants}

def by_a_flag():
    if OFFLINE:
        return None
    sleep(1)


def by_a_number():
    if TRIES == 0:
        return None
    sleep(1)


def by_a_text():
    if MODE == "dry":
        return None
    sleep(1)


def in_a_loop():
    for _ in range(TRIES):
        sleep(1)
        break


def for_each_letter():
    for _ in MODE:
        sleep(1)
        break


def for_each_name():
    for _ in NAMES:
        sleep(1)
        break
"#
    );
    let mut web = String::from("from app import work\n");
    for line in work.lines() {
        if let Some(call) = line
            .strip_prefix("def ")
            .and_then(|l| l.strip_suffix("():"))
        {
            web.push_str(&format!(
                "\n\nasync def on_{call}():\n    work.{call}()  # {tier} EFF101\n"
            ));
        }
    }
    let mut files = vec![("app/work.py", work.as_str()), ("app/web.py", &web)];
    files.extend(others);
    check_tiers(name, "EFF101", &files);
}

const PLAIN: &str = "OFFLINE = False\nTRIES = 3\nMODE = \"live\"\nNAMES = (\"a\", \"b\")\n";
const BINDS: &str = "from app import work\n\n\ndef main():\n    work.OFFLINE = True\n    \
                     work.TRIES = 0\n    work.MODE = \"dry\"\n    work.NAMES = ()\n";

#[test]
fn a_constant_another_module_binds_again_decides_no_exact_claim() {
    check(
        "constant-elsewhere",
        PLAIN,
        "heuristic",
        &[("app/cli.py", BINDS)],
    );
    let renamed = BINDS.replace("def main", "target = work\n\n\ndef main");
    let renamed = renamed.replace("    work.", "    target.");
    check(
        "constant-renamed",
        PLAIN,
        "heuristic",
        &[("app/cli.py", &renamed)],
    );
}

/// The stores of a test module run under the test runner alone, and a store of another name says
/// nothing of the constant.
#[test]
fn a_constant_no_production_code_binds_again_decides_its_branches() {
    check("constant-kept", PLAIN, "exact", &[]);
    check(
        "constant-in-tests",
        PLAIN,
        "exact",
        &[("tests/test_work.py", BINDS)],
    );
    let other = "from app import work\n\n\ndef main():\n    work.VERBOSE = True\n";
    check("constant-other", PLAIN, "exact", &[("app/cli.py", other)]);
}

/// A call the constant's own value leaves out stays left out, and a name the module binds is not
/// taken as unbound.
#[test]
fn the_store_elsewhere_adds_no_report() {
    let work = "from time import sleep\n\nIS_SYNC = False\n\n\nasync def poll():\n    if IS_SYNC:\n        \
                sleep(1)\n\n\nasync def missing():\n    try:\n        IS_SYNC\n    except NameError:\n        \
                sleep(1)\n";
    let cli = "from app import work\n\n\ndef main():\n    work.IS_SYNC = True\n";
    check_tiers(
        "constant-opens",
        "EFF101",
        &[("app/work.py", work), ("app/cli.py", cli)],
    );
}

/// The call was made on every path that returns. The constant decides only whether it returned.
#[test]
fn a_call_made_before_the_branch_stays_exact() {
    let work = r#"from time import sleep

OFFLINE = False


def pause():
    try:
        sleep(1)
    except Exception:
        if not OFFLINE:
            raise


async def show():
    pause()  # exact EFF101
"#;
    let cli = "from app import work\n\n\ndef main():\n    work.OFFLINE = True\n";
    check_tiers(
        "constant-called",
        "EFF101",
        &[("app/work.py", work), ("app/cli.py", cli)],
    );
}

/// The claims about each iteration, a lock taken again, and an implementation that never returns.
#[test]
fn the_other_exact_claims_leave_the_constant_open_too() {
    let work = |tier: &str| {
        format!(
            r#"import sqlite3
import threading
from time import sleep

import pandas as pd

SKIP = False
lock = threading.Lock()


def queries(conn: sqlite3.Connection, rows: list[int]):
    for row in rows:
        if SKIP:
            continue
        conn.execute("SELECT ?", (row,))  # {tier} EFF103


def grow(rows: list[pd.DataFrame]):
    out = pd.DataFrame()
    for row in rows:
        if SKIP:
            continue
        out = pd.concat([out, row])  # {tier} DATA101
    return out


def take():
    if SKIP:
        return None
    with lock:
        return None


def take_again():
    with lock:
        take()  # {tier} EFF109


class Base:
    def load(self):
        sleep(1)


class Refusing(Base):
    def load(self):
        if not SKIP:
            raise NotImplementedError
        return None


async def show(source: Base):
    source.load()  # {tier} EFF101
"#
        )
    };
    let rules = "EFF101,EFF103,EFF109,DATA101";
    check_tiers("constant-rules", rules, &[("app/work.py", &work("exact"))]);
    let cli = "from app import work\n\n\ndef main():\n    work.SKIP = True\n";
    check_tiers(
        "constant-rules-open",
        rules,
        &[("app/work.py", &work("heuristic")), ("app/cli.py", cli)],
    );
}
