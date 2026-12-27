//! A constant of a module another module of the project binds again decides no branch of the
//! functions reading it, end to end through the tiers of the rules that claim what every run does:
//! `work.OFFLINE = True` elsewhere skips the wait a function makes while the name is false.

mod common;

use common::check_tiers;

/// `app/work.py` with `constants` at its top, called by the handlers of `app/web.py`, each line of
/// whose calls asks for the report `tier` names.
fn check(name: &str, constants: &str, tier: &str, others: &[(&str, &str)]) {
    let work = format!(
        r#"from functools import wraps
from time import sleep
from typing import Final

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


def online(fn):
    @wraps(fn)
    def wrapper():
        if OFFLINE:
            return None
        return fn()

    return wrapper


@online
def through_a_wrapper():
    sleep(1)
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
const FINAL: &str = "OFFLINE: Final = False\nTRIES: Final = 3\nMODE: Final = \"live\"\n\
                     NAMES: Final = (\"a\", \"b\")\n";
const BINDS: &str = "from app import work\n\n\ndef main():\n    work.OFFLINE = True\n    \
                     work.TRIES = 0\n    work.MODE = \"dry\"\n    work.NAMES = ()\n";

#[test]
fn a_constant_another_module_binds_again_decides_no_branch() {
    check(
        "constant-elsewhere",
        PLAIN,
        "heuristic",
        &[("app/cli.py", BINDS)],
    );
}

/// A store under a name heki reads only from a call is no static binding.
#[test]
fn a_constant_no_statement_elsewhere_binds_decides_its_branches() {
    check("constant-kept", PLAIN, "exact", &[]);
    let patches = "from app import work\n\n\ndef main():\n    setattr(work, \"OFFLINE\", True)\n";
    check(
        "constant-patched",
        PLAIN,
        "exact",
        &[("app/cli.py", patches)],
    );
}

/// The stores of a test module run under the test runner alone.
#[test]
fn a_constant_the_tests_bind_decides_the_branches_of_production_code() {
    check(
        "constant-in-tests",
        PLAIN,
        "exact",
        &[("tests/test_work.py", BINDS)],
    );
}

/// The store opens the branch the module's own value keeps closed.
#[test]
fn a_call_behind_a_flag_another_module_sets_runs() {
    let check = |cli: &str, mark: &str| {
        let work = format!(
            "from time import sleep\n\nIS_SYNC = False\n\n\nasync def poll():\n    if IS_SYNC:\n        \
             sleep(1){mark}\n"
        );
        check_tiers(
            "constant-opens",
            "EFF101",
            &[("app/work.py", &work), ("app/cli.py", cli)],
        );
    };
    check(
        "from app import work\n\n\ndef main():\n    return work.IS_SYNC\n",
        "",
    );
    check(
        "from app import work\n\n\ndef main():\n    work.IS_SYNC = True\n",
        "  # exact EFF101",
    );
}

/// The branch the store opens deletes a name whose load the function takes for one that raises.
#[test]
fn a_name_another_module_deletes_may_be_unbound() {
    let work = |cli: &str, tier: &str| {
        check_tiers(
            "constant-deleted",
            "EFF101",
            &[
                (
                    "app/work.py",
                    "from time import sleep\n\nENABLED = object()\n\n\ndef run():\n    try:\n        \
                     ENABLED\n    except NameError:\n        return None\n    sleep(1)\n",
                ),
                (
                    "app/web.py",
                    &format!(
                        "from app import work\n\n\nasync def on_run():\n    work.run()  # {tier} EFF101\n"
                    ),
                ),
                ("app/cli.py", cli),
            ],
        );
    };
    work(
        "from app import work\n\n\ndef before():\n    return work.ENABLED\n",
        "exact",
    );
    work(
        "from app import work\n\n\ndef before():\n    del work.ENABLED\n",
        "heuristic",
    );
}

/// The length of the text the module writes says nothing of the names bound later.
#[test]
fn the_items_of_a_text_bound_elsewhere_are_not_known() {
    for keys in ["a,b", "alpha,beta,gamma,delta"] {
        let work = format!(
            "import sqlite3\n\nKEYS = \"{keys}\"\n\n\ndef load(conn: sqlite3.Connection):\n    \
             for key in KEYS.split(\",\"):\n        \
             conn.execute(\"SELECT ?\", (key,))  # heuristic EFF103\n"
        );
        let cli = "from app import work\n\n\ndef main(names):\n    work.KEYS = names\n";
        check_tiers(
            "constant-items",
            "EFF103",
            &[("app/work.py", &work), ("app/cli.py", cli)],
        );
    }
}

/// Type checkers refuse the stores.
#[test]
fn a_final_constant_decides_its_branches() {
    check("constant-final", FINAL, "exact", &[("app/cli.py", BINDS)]);
}
