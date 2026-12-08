//! Values that change from run to run, end to end through the real binary: the
//! `nondeterminism` token of effect boundaries with the ecosystem catalog's list of calls
//! giving the time of the call (`time.time`, `datetime.datetime.now`) or a random value
//! (`random.random`, `uuid.uuid4`), and the `nondeterminism` key of `[[tool.heki.ecosystem]]`.

mod common;

use common::Project;
use serde_json::Value;

/// The tagged calls: the import, the call, the catalog symbol, and whether it reads the clock.
const TAGGED: &[(&str, &str, &str, bool)] = &[
    ("import time", "time.time()", "time.time", true),
    ("import time", "time.time_ns()", "time.time_ns", true),
    ("import time", "time.monotonic()", "time.monotonic", true),
    ("import time", "time.monotonic_ns()", "time.monotonic_ns", true),
    ("import time", "time.perf_counter()", "time.perf_counter", true),
    ("import time", "time.perf_counter_ns()", "time.perf_counter_ns", true),
    ("import time", "time.process_time()", "time.process_time", true),
    ("import time", "time.process_time_ns()", "time.process_time_ns", true),
    ("import time", "time.thread_time()", "time.thread_time", true),
    ("import time", "time.thread_time_ns()", "time.thread_time_ns", true),
    (
        "import time",
        "time.clock_gettime(time.CLOCK_REALTIME)",
        "time.clock_gettime",
        true,
    ),
    (
        "import time",
        "time.clock_gettime_ns(time.CLOCK_REALTIME)",
        "time.clock_gettime_ns",
        true,
    ),
    ("import datetime", "datetime.datetime.now()", "datetime.datetime.now", true),
    ("import datetime", "datetime.datetime.utcnow()", "datetime.datetime.utcnow", true),
    ("import datetime", "datetime.datetime.today()", "datetime.datetime.today", true),
    ("import datetime", "datetime.date.today()", "datetime.date.today", true),
    ("import uuid", "uuid.uuid1()", "uuid.uuid1", true),
    ("import uuid", "uuid.uuid6()", "uuid.uuid6", true),
    ("import uuid", "uuid.uuid7()", "uuid.uuid7", true),
    ("import random", "random.random()", "random.random", false),
    ("import random", "random.randint(1, 6)", "random.randint", false),
    ("import random", "random.randrange(10)", "random.randrange", false),
    ("import random", "random.choice([1, 2])", "random.choice", false),
    ("import random", "random.choices([1, 2], k=2)", "random.choices", false),
    ("import random", "random.shuffle([1, 2])", "random.shuffle", false),
    ("import random", "random.sample([1, 2], 1)", "random.sample", false),
    ("import random", "random.uniform(0, 1)", "random.uniform", false),
    ("import random", "random.triangular()", "random.triangular", false),
    ("import random", "random.getrandbits(8)", "random.getrandbits", false),
    ("import random", "random.randbytes(8)", "random.randbytes", false),
    ("import random", "random.gauss()", "random.gauss", false),
    ("import random", "random.normalvariate()", "random.normalvariate", false),
    ("import random", "random.lognormvariate(0, 1)", "random.lognormvariate", false),
    ("import random", "random.expovariate()", "random.expovariate", false),
    ("import random", "random.vonmisesvariate(0, 1)", "random.vonmisesvariate", false),
    ("import random", "random.gammavariate(1, 1)", "random.gammavariate", false),
    ("import random", "random.betavariate(1, 1)", "random.betavariate", false),
    ("import random", "random.paretovariate(1)", "random.paretovariate", false),
    ("import random", "random.weibullvariate(1, 1)", "random.weibullvariate", false),
    ("import random", "random.binomialvariate(10)", "random.binomialvariate", false),
    ("import random", "random.SystemRandom().random()", "random.SystemRandom", false),
    ("import secrets", "secrets.token_bytes()", "secrets.token_bytes", false),
    ("import secrets", "secrets.token_hex()", "secrets.token_hex", false),
    ("import secrets", "secrets.token_urlsafe()", "secrets.token_urlsafe", false),
    ("import secrets", "secrets.choice([1, 2])", "secrets.choice", false),
    ("import secrets", "secrets.randbelow(10)", "secrets.randbelow", false),
    ("import secrets", "secrets.randbits(8)", "secrets.randbits", false),
    ("import secrets", "secrets.SystemRandom().random()", "secrets.SystemRandom", false),
    ("import os", "os.urandom(8)", "os.urandom", false),
    ("import os", "os.getrandom(8)", "os.getrandom", false),
    ("import uuid", "uuid.uuid4()", "uuid.uuid4", false),
];

/// Calls the catalog leaves untagged: a generator the project seeds and what makes a sequence
/// repeatable, the no-argument forms of the time conversions, functions deterministic in their
/// arguments, and values the same on every call of one run.
const UNTAGGED: &str = r#"import datetime
import os
import random
import secrets
import threading
import time
import uuid


def seeded() -> int:
    rng = random.Random(42)
    return rng.choice([1, 2]) + rng.randint(1, 6)


def reseeds() -> None:
    random.seed(1)
    random.setstate(random.getstate())


def unseeded_generator() -> float:
    return random.Random().random()


def converts_the_time() -> str:
    return time.strftime("%Y") + time.asctime() + time.ctime() + str(time.localtime()) + str(time.gmtime())


def from_a_name() -> uuid.UUID:
    return uuid.uuid5(uuid.NAMESPACE_DNS, "example.org")


def compares() -> bool:
    return secrets.compare_digest("a", "b")


def where_it_runs() -> int:
    return uuid.getnode() + time.timezone + len(time.tzname) + os.getpid() + threading.get_ident()


def sleeps() -> None:
    time.sleep(1)


def injected(clock=time.time, today=datetime.date.today) -> float:
    return clock()
"#;

/// Line, target, message, and sites of each `EFF201` report of `tree` (`(path, text)` pairs
/// written next to `pkg/__init__.py`) under a boundary over `pkg.generate` with `boundary`'s
/// keys, followed by `rest` (more tables).
fn reports(
    name: &str,
    boundary: &str,
    rest: &str,
    tree: &[(&str, &str)],
) -> Vec<(u64, String, String, u64)> {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"EFF201\"]\n\n[[tool.heki.effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.generate.*\"]\n{boundary}\n{rest}"
        ),
    )
    .write("pkg/__init__.py", "");
    for (path, text) in tree {
        p.write(path, text);
    }
    let (code, stdout, stderr) = p.check(&["--output-format", "json"]);
    assert!(code == 0 || code == 1, "{stdout}{stderr}");
    let diags: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let mut found: Vec<_> = diags
        .iter()
        .map(|d| {
            (
                d["line"].as_u64().unwrap(),
                d["target"].as_str().unwrap().to_owned(),
                d["message"].as_str().unwrap().to_owned(),
                d["sites"].as_u64().unwrap_or(1),
            )
        })
        .collect();
    found.sort();
    found
}

fn messages(found: &[(u64, String, String, u64)]) -> Vec<&str> {
    found.iter().map(|(_, _, m, _)| m.as_str()).collect()
}

const FORBID: &str = "forbid = [\"nondeterminism\"]\n";

/// What a report of the function `f` calling `symbol` says.
fn says(f: &str, symbol: &str, clock: bool, via: &str) -> String {
    let does = if clock {
        "reads the clock"
    } else {
        "draws a random value"
    };
    format!("`{f}` {does} (calls `{symbol}`{via}), which effect boundary `pure` forbids")
}

#[test]
fn each_tagged_call_is_reported_with_the_symbol_it_calls() {
    let mut source = String::new();
    let mut expected = Vec::new();
    for (i, (import, call, symbol, clock)) in TAGGED.iter().enumerate() {
        source.push_str(&format!("def f{i}():\n    {import}\n\n    return {call}\n\n\n"));
        expected.push((
            u64::try_from(6 * i + 4).unwrap(),
            "pure:nondeterminism".to_owned(),
            says(&format!("f{i}"), symbol, *clock, ""),
            1,
        ));
    }
    let found = reports(
        "nondet_each_row",
        FORBID,
        "",
        &[("pkg/generate.py", &source)],
    );
    assert_eq!(found, expected);
}

#[test]
fn untagged_calls_and_references_are_not_reported() {
    let found = reports(
        "nondet_untagged",
        FORBID,
        "",
        &[("pkg/generate.py", UNTAGGED)],
    );
    assert_eq!(found, Vec::new());
}

#[test]
fn imported_names_aliases_and_helpers_name_the_catalog_symbol() {
    let generate = r#"from datetime import date
from datetime import datetime as dt
import random as rnd
from uuid import uuid4

from pkg import helpers


def stamp() -> str:
    return date.today().isoformat() + dt.now().isoformat()


def roll() -> float:
    return rnd.random()


def ident() -> str:
    return str(uuid4())


def total() -> float:
    return helpers.elapsed() + helpers.elapsed()


def pure(x: int) -> int:
    return x + 1
"#;
    let helpers = r#"import time


def elapsed() -> float:
    return time.perf_counter() - time.monotonic()
"#;
    let tree = [("pkg/generate.py", generate), ("pkg/helpers.py", helpers)];
    let found = reports("nondet_forms", FORBID, "", &tree);
    assert_eq!(
        messages(&found),
        [
            says("stamp", "datetime.date.today", true, "").as_str(),
            &says("roll", "random.random", false, ""),
            &says("ident", "uuid.uuid4", false, ""),
            &says(
                "total",
                "time.perf_counter",
                true,
                " via `pkg.helpers.elapsed`"
            ),
        ]
    );
    // One report per scope function counts every site.
    let sites: Vec<u64> = found.iter().map(|(.., sites)| *sites).collect();
    assert_eq!(sites, [2, 1, 1, 2]);
    // An allowed callee's calls are allowed: a catalog symbol, or the project function calling it.
    let allowed = reports(
        "nondet_allowed",
        "forbid = [\"nondeterminism\"]\nallowed-callees = [\"uuid.uuid4\", \"pkg.helpers.elapsed\"]\n",
        "",
        &tree,
    );
    assert_eq!(
        messages(&allowed),
        [
            says("stamp", "datetime.date.today", true, "").as_str(),
            &says("roll", "random.random", false, ""),
        ]
    );
}

#[test]
fn the_ecosystem_key_adds_and_takes_off_rows() {
    let generate = r#"import random
import uuid

import pendulum


def when() -> str:
    return str(pendulum.now())


def ident() -> str:
    return str(uuid.uuid4())


def roll() -> float:
    return random.random()
"#;
    let tree = [("pkg/generate.py", generate)];
    let found = reports(
        "nondet_ecosystem",
        FORBID,
        "[[tool.heki.ecosystem]]\nsymbol = \"pendulum.now\"\nnondeterminism = \"clock\"\n\n[[tool.heki.ecosystem]]\nsymbol = \"uuid.uuid4\"\nnondeterminism = false\n\n[[tool.heki.ecosystem]]\nsymbol = \"random.random\"\nexcluded = true\n",
        &tree,
    );
    assert_eq!(
        messages(&found),
        [says("when", "pendulum.now", true, "").as_str()]
    );
    // A user row may say a library call draws a random value.
    let random = reports(
        "nondet_ecosystem_random",
        FORBID,
        "[[tool.heki.ecosystem]]\nsymbol = \"pendulum.now\"\nnondeterminism = \"random\"\n",
        &tree,
    );
    assert_eq!(
        messages(&random),
        [
            says("when", "pendulum.now", false, "").as_str(),
            &says("ident", "uuid.uuid4", false, ""),
            &says("roll", "random.random", false, ""),
        ]
    );
}

#[test]
fn a_boundary_forbidding_both_tokens_reports_each() {
    let generate = r#"import os
import time


def build() -> str:
    return os.getenv("HOME", "") + str(time.time())
"#;
    let found = reports(
        "nondet_both_tokens",
        "forbid = [\"reads-environment\", \"nondeterminism\"]\n",
        "",
        &[("pkg/generate.py", generate)],
    );
    let targets: Vec<&str> = found.iter().map(|(_, t, ..)| t.as_str()).collect();
    assert_eq!(targets, ["pure:nondeterminism", "pure:reads-environment"]);
    assert_eq!(
        messages(&found),
        [
            says("build", "time.time", true, "").as_str(),
            "`build` reads the environment (calls `os.getenv`), which effect boundary `pure` forbids",
        ]
    );
    // Without the token, the clock is no concern of the boundary.
    let environment_only = reports(
        "nondet_environment_only",
        "forbid = [\"reads-environment\"]\n",
        "",
        &[("pkg/generate.py", generate)],
    );
    assert_eq!(environment_only.len(), 1);
}
