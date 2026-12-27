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
    if TRIES > 5:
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
        if let Some(call) = line.strip_prefix("def ").and_then(|l| l.strip_suffix("():")) {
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
                     work.TRIES = 0\n    setattr(work, \"MODE\", \"\")\n    work.NAMES = ()\n";

#[test]
fn a_constant_another_module_binds_again_decides_no_branch() {
    check("constant-elsewhere", PLAIN, "heuristic", &[("app/cli.py", BINDS)]);
}

/// Type checkers refuse the stores.
#[test]
fn a_final_constant_decides_its_branches() {
    check("constant-final", FINAL, "exact", &[("app/cli.py", BINDS)]);
}
