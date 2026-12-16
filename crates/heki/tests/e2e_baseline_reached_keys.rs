//! Ratchet baseline keys of contract reports, end to end through the real binary. A version 8
//! baseline keys a contract report by what its code reaches, so splitting, merging, reordering,
//! spelling another way, or renaming contracts keeps every entry, and a site that contracts of
//! one kind both report is one report. A version 7 file keeps matching its own keys until
//! `heki baseline upgrade` or a whole `--update-baseline` rewrites it, and a run over part of the
//! project does not rewrite it. `MUT101` and `MUT111` entries name the cached property.

mod common;

use common::Project;
use serde_json::Value;

/// This heki: the workspace shares one version.
const RUNNING: &str = env!("CARGO_PKG_VERSION");

const STORE: &str = "\
class Store:
    def __init__(self) -> None:
        self._items: list[str] = []
        self._count = 0

    def add(self, item: str) -> None:
        self._items.append(item)
        self._count += 1
";

/// `reset` writes `Store._items` and `Store._count` from outside the class.
const APP: &str = "\
from pkg.core.store import Store


def reset(store: Store) -> None:
    store._items = []
    store._count = 0
";

const ALLOWED: &str = "allowed-writers = [\"pkg.core.store.Store.*\"]\n";

/// The same two private members of `Store`, as contracts of several shapes write them.
const MERGED: &str = "\
[[write-owners]]
name = \"store-private\"
targets = [\"pkg.core.store.Store._items\", \"pkg.core.store.Store._count\"]
";

const REORDERED: &str = "\
[[write-owners]]
name = \"store-private\"
targets = [\"pkg.core.store.Store._count\", \"pkg.core.store.Store._items\"]
";

const GLOB: &str = "\
[[write-owners]]
name = \"store-state\"
targets = [\"pkg.core.store.Store._*\"]
";

const TABLE: &str = "\
[[write-owners]]
name = \"store-private\"
targets = [{ classes = \"pkg.core.store.Store\", attributes = \"_[!_]*\" }]
";

/// Two contracts, both of which name `Store._items`.
const SPLIT: &str = "\
[[write-owners]]
name = \"store-items\"
targets = [\"pkg.core.store.Store._items\"]

[[write-owners]]
name = \"store-private\"
targets = [{ classes = \"pkg.core.store.Store\", attributes = \"_[!_]*\" }]
";

/// A project with `pkg/core/store.py` and `pkg/app.py`, and one configuration file per
/// contract shape in `cfg/`, each with `allowed-writers` and the baseline `base.toml`.
fn store_project(name: &str) -> Project {
    let p = Project::new(name);
    p.write("pkg/__init__.py", "")
        .write("pkg/core/__init__.py", "")
        .write("pkg/core/store.py", STORE)
        .write("pkg/app.py", APP);
    for (file, contracts) in [
        ("merged", MERGED),
        ("reordered", REORDERED),
        ("glob", GLOB),
        ("table", TABLE),
        ("split", SPLIT),
    ] {
        // Each contract allows the class's own methods to write.
        let tables: String = (contracts.split_inclusive('\n'))
            .map(|line| match line.starts_with("targets = ") {
                true => format!("{line}{ALLOWED}"),
                false => line.to_owned(),
            })
            .collect();
        p.write(
            &format!("cfg/{file}.toml"),
            &format!("baseline = \"base.toml\"\n\n[lint]\nselect = [\"MUT201\"]\n\n{tables}"),
        );
    }
    p
}

/// `heki check --config cfg/<config>.toml <args>`.
fn check(p: &Project, config: &str, args: &[&str]) -> (i32, String, String) {
    let file = format!("cfg/{config}.toml");
    let mut all = vec!["check", "--config", file.as_str()];
    all.extend_from_slice(args);
    p.heki(&all)
}

/// The two `MUT201` entries of `reset`, which the contracts of `contracts` report.
fn store_entries(contracts: &str) -> String {
    ["_count", "_items"]
        .map(|attr| {
            format!(
                "  {{ rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"reset\", \
                 target = \"pkg.core.store.Store.{attr}\", heuristic = 1, contracts = [{contracts}] }},\n"
            )
        })
        .concat()
}

#[test]
fn contract_changes_keep_the_entries_of_what_the_code_writes() {
    let p = store_project("reached_split_merge");
    let (code, _, stderr) = check(&p, "merged", &["--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    let expected = format!(
        "version = 8\nwritten-by = \"{RUNNING}\"\nentries = [\n{}]\n",
        store_entries("\"store-private\"")
    );
    assert!(written.ends_with(&expected), "{written}");
    for config in ["merged", "reordered", "glob", "table", "split"] {
        let (code, stdout, stderr) = check(&p, config, &["--output-format", "concise"]);
        assert_eq!(code, 0, "`{config}` keeps the entries:\n{stdout}{stderr}");
        assert!(
            stderr.contains("no reports besides the 2 recorded in base.toml."),
            "{config}: {stderr}"
        );
    }
    // A rewrite names the contracts of the configuration it runs with.
    let (code, _, stderr) = check(&p, "split", &["--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    let items = "contracts = [\"store-items\", \"store-private\"]";
    assert!(written.contains(items), "{written}");
    assert_eq!(written.matches("rule_code").count(), 2, "{written}");
}

#[test]
fn a_site_two_contracts_of_one_kind_report_is_one_report() {
    let p = store_project("reached_fold");
    let (code, stdout, stderr) = check(&p, "split", &["--no-baseline", "--output-format", "json"]);
    assert_eq!(code, 1, "{stderr}");
    let reports: Vec<Value> = serde_json::from_str(&stdout).unwrap();
    let lines: Vec<u64> = (reports.iter())
        .map(|d| d["line"].as_u64().unwrap())
        .collect();
    assert_eq!(lines, [5, 6], "one report per write:\n{stdout}");
    let contracts: Vec<&str> = (reports[0]["contract_locations"].as_array().unwrap().iter())
        .map(|l| l["message"].as_str().unwrap())
        .filter(|m| m.starts_with("write-owners contract"))
        .collect();
    assert_eq!(
        contracts,
        [
            "write-owners contract `store-items`",
            "write-owners contract `store-private`"
        ],
        "the report stands for both contracts:\n{stdout}"
    );
}

/// `clear` calls a private helper that writes `Store._items` and `Store._count`.
const HELPER: &str = "\
from pkg.core.store import Store


def _reset(store: Store) -> None:
    store._items = []
    store._count = 0


def clear(store: Store) -> None:
    _reset(store)
";

#[test]
fn a_member_two_reports_of_one_call_reach_counts_once() {
    let p = store_project("reached_helper");
    p.write("pkg/app.py", HELPER);
    // `store-items` reports `_items` at the call, `store-private` both members.
    let (code, stdout, _) = check(
        &p,
        "split",
        &["--no-baseline", "--output-format", "concise"],
    );
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(
        stdout.matches("pkg/app.py:10:5: MUT201").count(),
        2,
        "{stdout}"
    );
    let entries = "entries = [\n\
         \x20 { rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"clear\", target = \"pkg.core.store.Store._count\", heuristic = 1, contracts = [\"store-private\"] },\n\
         \x20 { rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"clear\", target = \"pkg.core.store.Store._items\", heuristic = 1, contracts = [\"store-items\", \"store-private\"] },\n]\n";
    // Written anew, and written again from a file of the same keys.
    for _ in 0..2 {
        let (code, _, stderr) = check(&p, "split", &["--update-baseline"]);
        assert_eq!(code, 0, "{stderr}");
        let written = p.read("base.toml");
        assert!(written.ends_with(entries), "{written}");
    }
    let (code, stdout, stderr) = check(&p, "glob", &["--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
}

#[test]
fn a_report_suppressed_inline_names_the_member_it_writes() {
    let p = store_project("reached_suppressed");
    p.write(
        "pkg/app.py",
        &APP.replace(
            "store._items = []",
            "store._items = []  # heki: ignore[MUT201]",
        ),
    );
    let (code, _, stderr) = check(
        &p,
        "table",
        &["--no-baseline", "--report-suppressed", "suppressed.json"],
    );
    assert_eq!(code, 1, "{stderr}");
    let suppressed: Value = serde_json::from_str(&p.read("suppressed.json")).unwrap();
    let targets: Vec<&str> = (suppressed["suppressed"].as_array().unwrap().iter())
        .map(|e| e["target"].as_str().unwrap())
        .collect();
    assert_eq!(targets, ["pkg.core.store.Store._items"], "{suppressed}");
}

/// A version 7 file with the `MUT201` entries of `reset` keyed by the contracts' spellings, as
/// heki 0.30.0 wrote it for [`SPLIT`]: both contracts report the write of `_items`, and the
/// table's entry counts it with the write of `_count`.
fn version_7() -> String {
    let table = "{ classes = \\\"pkg.core.store.Store\\\", attributes = \\\"_[!_]*\\\" }";
    format!(
        "version = 7\nwritten-by = \"0.29.0\"\nentries = [\n\
         {{ rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"reset\", target = \"pkg.core.store.Store._items\", heuristic = 1, contracts = [\"store-items\"] }},\n\
         {{ rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"reset\", target = \"{table}\", count = 2, heuristic = 2, contracts = [\"store-private\"] }},\n]\n"
    )
}

#[test]
fn a_version_7_file_matches_its_own_keys_until_it_is_rewritten() {
    let p = store_project("reached_version_7");
    p.write("base.toml", &version_7());
    let (code, stdout, stderr) = check(&p, "split", &["--output-format", "concise"]);
    assert_eq!(code, 0, "{stdout}{stderr}");

    // A run over part of the project would keep entries it cannot key again.
    let (code, _, stderr) = check(&p, "split", &["--update-baseline", "pkg/core"]);
    assert_eq!(code, 1, "{stderr}");
    assert!(
        stderr.contains(
            "not updated: it was written before version 8, which keys some reports another way, and this run covers part of the project"
        ),
        "{stderr}"
    );
    assert_eq!(p.read("base.toml"), version_7());

    // The entry of `_items` already has its key: the table's entry moves to `_count`.
    let (code, stdout, stderr) = p.heki(&["baseline", "upgrade", "--config", "cfg/split.toml"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let flat: String = (stderr.lines())
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ") + "\n")
        .collect();
    assert!(
        flat.contains("re-keyed, target changed: MUT201 1\n"),
        "{stderr}"
    );
    assert!(!flat.contains("recorded"), "nothing is recorded:\n{stderr}");
    let written = p.read("base.toml");
    let expected = format!(
        "version = 8\nwritten-by = \"{RUNNING}\"\nentries = [\n\
         \x20 {{ rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"reset\", target = \"pkg.core.store.Store._count\", heuristic = 1, contracts = [\"store-private\"] }},\n\
         \x20 {{ rule_code = \"MUT201\", path = \"pkg/app.py\", qualname = \"reset\", target = \"pkg.core.store.Store._items\", heuristic = 1, contracts = [\"store-items\", \"store-private\"] }},\n]\n"
    );
    assert!(written.ends_with(&expected), "{written}");
    for config in ["merged", "glob"] {
        let (code, stdout, stderr) = check(&p, config, &["--output-format", "concise"]);
        assert_eq!(code, 0, "{config}:\n{stdout}{stderr}");
    }

    // A whole `--update-baseline` rewrites a version 7 file as version 8 too.
    p.write("base.toml", &version_7());
    let (code, _, stderr) = check(&p, "split", &["--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    assert!(written.contains("version = 8\n"), "{written}");
    assert!(
        written.contains("target = \"pkg.core.store.Store._count\""),
        "{written}"
    );

    // A run over part of the project rewrites the entries it decides when it keeps only entries
    // whose keys stay: an `EFF101` entry names its call in every version.
    p.write("jobs/__init__.py", "").write(
        "jobs/io.py",
        "import time\n\n\nasync def handler() -> None:\n    time.sleep(1)\n",
    );
    let both = p
        .read("cfg/split.toml")
        .replace("select = [\"MUT201\"]", "select = [\"MUT201\", \"EFF101\"]");
    p.write("cfg/both.toml", &both);
    let sleeping = "{ rule_code = \"EFF101\", path = \"jobs/io.py\", qualname = \"handler\", target = \"time.sleep\" }";
    p.write(
        "base.toml",
        &version_7().replace("entries = [\n", &format!("entries = [\n{sleeping},\n")),
    );
    let (code, _, stderr) = check(&p, "both", &["--update-baseline", "pkg"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    let kept = expected.replace("entries = [\n", &format!("entries = [\n  {sleeping},\n"));
    assert!(written.ends_with(&kept), "{written}");
}

const ENVIRONMENT: &str = "\
import os


def home() -> str:
    return os.environ.get(\"HOME\", \"\")
";

#[test]
fn renaming_or_splitting_an_effect_boundary_keeps_its_entries() {
    let p = Project::new("reached_boundaries");
    p.write("pkg/__init__.py", "")
        .write("pkg/app.py", ENVIRONMENT);
    let boundary = |name: &str, scope: &str| {
        format!(
            "[[effect-boundaries]]\nname = \"{name}\"\nscopes = [\"{scope}\"]\nforbid = [\"reads-environment\"]\n\n"
        )
    };
    let one = boundary("no-environment-reads", "pkg.*");
    let configs = [
        ("one", one.clone()),
        ("renamed", boundary("pkg-pure", "pkg.*")),
        ("two", boundary("app-pure", "pkg.app.*") + &one),
    ];
    for (file, tables) in &configs {
        p.write(
            &format!("cfg/{file}.toml"),
            &format!("baseline = \"base.toml\"\n\n[lint]\nselect = [\"EFF201\"]\n\n{tables}"),
        );
    }
    let (code, _, stderr) = check(&p, "one", &["--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    assert!(
        written.contains(
            "{ rule_code = \"EFF201\", path = \"pkg/app.py\", qualname = \"home\", target = \"reads-environment\", heuristic = 1, contracts = [\"no-environment-reads\"] }"
        ),
        "{written}"
    );
    for config in ["renamed", "two"] {
        let (code, stdout, stderr) = check(&p, config, &["--output-format", "concise"]);
        assert_eq!(code, 0, "{config}:\n{stdout}{stderr}");
    }
    let (code, stdout, _) = check(&p, "two", &["--no-baseline", "--output-format", "concise"]);
    assert_eq!(code, 1, "{stdout}");
    assert_eq!(stdout.matches("EFF201").count(), 1, "one report:\n{stdout}");
}

/// `home` calls `Store.save`, `Store.load` and `os.getenv`.
const FORBIDDEN_CALLS: &str = "\
import os

from pkg.store import Store


def home(store: Store) -> str:
    store.save()
    store.load()
    return os.getenv(\"HOME\", \"\")
";

/// A `forbid-calls` report is keyed by the function each of its calls runs, not by the target
/// that matches it: spelling the targets as globs or by the short name of the class keeps every
/// entry, and one report of the calls of two methods has an entry for each.
#[test]
fn respelling_forbidden_calls_keeps_their_entries() {
    let p = Project::new("reached_forbidden_calls");
    p.write("pkg/__init__.py", "")
        .write(
            "pkg/store.py",
            "class Store:\n    def save(self) -> None:\n        pass\n\n    def load(self) -> None:\n        pass\n",
        )
        .write("pkg/app.py", FORBIDDEN_CALLS);
    let configs = [
        (
            "listed",
            r#""pkg.store.Store.save", "pkg.store.Store.load", "os.getenv""#,
        ),
        ("globbed", r#""pkg.store.Store.*", "os.*""#),
        ("short", r#""Store.save", "Store.load", "os.getenv""#),
    ];
    for (file, targets) in configs {
        p.write(
            &format!("cfg/{file}.toml"),
            &format!(
                "baseline = \"base.toml\"\n\n[lint]\nselect = [\"EFF201\"]\n\n[[effect-boundaries]]\nname = \"pure\"\nscopes = [\"pkg.app.*\"]\nforbid-calls = [{targets}]\n"
            ),
        );
    }
    let (code, _, stderr) = check(&p, "listed", &["--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    for callee in ["os.getenv", "pkg.store.Store.load", "pkg.store.Store.save"] {
        let entry = format!(
            "{{ rule_code = \"EFF201\", path = \"pkg/app.py\", qualname = \"home\", target = \"calls:{callee}\", heuristic = 1, contracts = [\"pure\"] }}"
        );
        assert!(written.contains(&entry), "{entry}\n{written}");
    }
    for config in ["globbed", "short"] {
        let (code, stdout, stderr) = check(&p, config, &["--output-format", "concise"]);
        assert_eq!(code, 0, "{config}:\n{stdout}{stderr}");
    }
}

const PARSER: &str = "\
from functools import cached_property
from typing import Any


class Parser:
    def __init__(self, raw: dict[str, Any]) -> None:
        self.raw_obj = raw

    @cached_property
    def features(self) -> frozenset[str]:
        return frozenset(self.raw_obj.get(\"features\", ()))

    def parse_document(self, raw: dict[str, Any]) -> list[str]:
        self.raw_obj = raw
        return sorted(self.features)

    def parse_ref(self, raw: dict[str, Any]) -> bool:
        self.raw_obj = raw
        return \"x\" in self.features
";

#[test]
fn stale_cache_entries_name_the_cached_property() {
    let p = Project::new("reached_cached_property");
    p.write("pkg/__init__.py", "")
        .write("pkg/parser.py", PARSER);
    let (code, _, stderr) = p.heki(&[
        "check",
        "--select",
        "MUT101,MUT111",
        "--heuristic",
        "--baseline",
        "base.toml",
        "--update-baseline",
    ]);
    assert_eq!(code, 0, "{stderr}");
    let written = p.read("base.toml");
    let expected = "entries = [\n\
         \x20 { rule_code = \"MUT101\", path = \"pkg/parser.py\", qualname = \"Parser.features\", target = \"Parser.raw_obj->features\", count = 2, heuristic = 2 },\n\
         \x20 { rule_code = \"MUT111\", path = \"pkg/parser.py\", qualname = \"Parser.features\", target = \"Parser.features\", count = 2, heuristic = 2 },\n]\n";
    assert!(written.ends_with(expected), "{written}");
}

/// `heki check --baseline base.toml --update-baseline`, then the written file.
fn record(p: &Project) -> String {
    record_in(p, "base.toml")
}

/// `heki check --baseline <file> --update-baseline`, then the written file.
fn record_in(p: &Project, file: &str) -> String {
    let (code, _, stderr) = p.heki(&["check", "--baseline", file, "--update-baseline"]);
    assert_eq!(code, 0, "{stderr}");
    p.read(file)
}

/// The `pyproject.toml` of the contracts `contracts`, selecting `code`.
fn union_config(code: &str, contracts: &str) -> String {
    format!("[project]\nname = \"t\"\n\n[tool.heki.lint]\nselect = [\"{code}\"]\n\n{contracts}")
}

/// A project of `pkg/store.py`, `pkg/api.py` and the contracts `contracts`, selecting `code`.
fn union_project(name: &str, code: &str, contracts: &str, store: &str, api: &str) -> Project {
    let p = Project::new(name);
    p.write("pyproject.toml", &union_config(code, contracts))
        .write("pkg/__init__.py", "")
        .write("pkg/store.py", store)
        .write("pkg/api.py", api);
    p
}

const SUBCLASSES: &str = "\
class Store:
    _items: list[str]


class Local(Store):
    pass


class Remote(Store):
    pass
";

/// One write through a receiver of either of two classes is one site, which may reach the member
/// of either: its entry names both, and two writes, one of each, are new.
#[test]
fn a_write_through_a_union_receiver_is_one_entry_of_either_member() {
    let p = union_project(
        "reached_union_write",
        "MUT201",
        "[[tool.heki.write-owners]]\nname = \"private\"\ntargets = [\"pkg.store.Store._*\"]\nallowed-writers = [\"pkg.store.Store.*\"]\n",
        SUBCLASSES,
        "from pkg.store import Local, Remote\n\n\ndef clear(s: Local | Remote) -> None:\n    s._items = []\n",
    );
    let written = record(&p);
    assert!(
        written.contains(
            "target = \"pkg.store.Local._items|pkg.store.Remote._items\", heuristic = 1, contracts = [\"private\"] }"
        ),
        "{written}"
    );
    p.write(
        "pkg/api.py",
        "from pkg.store import Local, Remote\n\n\ndef clear(local: Local, remote: Remote) -> None:\n    local._items = []\n    remote._items = []\n",
    );
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--baseline",
        "base.toml",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains("Found 2 Ratchet regression(s)"),
        "{stdout}{stderr}"
    );
}

/// A call through a receiver of either of two classes, whose methods a contract both names, is
/// keyed by both methods: the entry of a call through a receiver of one class does not hold it.
#[test]
fn a_call_through_a_union_receiver_is_keyed_by_each_method_it_may_call() {
    let store = "class A:\n    def commit(self) -> None:\n        pass\n\n\nclass B:\n    def commit(self) -> None:\n        pass\n";
    let call = |types: &str| {
        format!("from pkg.store import A, B\n\n\ndef save(x: {types}) -> None:\n    x.commit()\n")
    };
    let p = union_project(
        "reached_union_call",
        "MUT204",
        "[[tool.heki.call-owners]]\nname = \"transactions\"\ntargets = [\"pkg.store.A.commit\", \"pkg.store.B.commit\"]\nallowed-callers = [\"pkg.store.*\"]\n",
        store,
        &call("A"),
    );
    let written = record(&p);
    assert!(
        written.contains("target = \"pkg.store.A.commit\", heuristic = 1"),
        "{written}"
    );
    p.write("pkg/api.py", &call("A | B"));
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--baseline",
        "base.toml",
        "--output-format",
        "concise",
    ]);
    assert_eq!(code, 1, "{stdout}{stderr}");
    assert!(
        stderr.contains(
            "baseline entry pkg/api.py::save MUT204 `pkg.store.A.commit|pkg.store.B.commit` allows 0 site(s), found 1"
        ),
        "{stderr}"
    );
}

/// A version 7 file of a site that two contracts with one target and a third with a glob report
/// keeps matching: the two report it under one key, as heki 0.30.0 wrote it.
#[test]
fn a_version_7_entry_of_two_contracts_with_one_target_counts_once() {
    let contract = |name: &str, target: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = [\"{target}\"]\nallowed-writers = [\"pkg.store.Store.*\"]\n\n"
        )
    };
    let p = union_project(
        "reached_v7_shared_target",
        "MUT201",
        &format!(
            "{}{}{}",
            contract("private", "pkg.store.Store._*"),
            contract("items", "pkg.store.Store._items"),
            contract("ops", "pkg.store.Store._items")
        ),
        SUBCLASSES,
        "from pkg.store import Store\n\n\ndef clear(s: Store) -> None:\n    s._items = []\n",
    );
    p.write(
        "base.toml",
        "version = 7\nwritten-by = \"0.30.0\"\nentries = [\n\
         \x20 { rule_code = \"MUT201\", path = \"pkg/api.py\", qualname = \"clear\", target = \"pkg.store.Store._*\", heuristic = 1, contracts = [\"private\"] },\n\
         \x20 { rule_code = \"MUT201\", path = \"pkg/api.py\", qualname = \"clear\", target = \"pkg.store.Store._items\", heuristic = 1, contracts = [\"items\", \"ops\"] },\n]\n",
    );
    let (code, stdout, stderr) = p.heki(&["check", "--baseline", "base.toml"]);
    assert_eq!(code, 0, "{stdout}{stderr}");
    let written = record(&p);
    assert!(
        written.ends_with(
            "entries = [\n  { rule_code = \"MUT201\", path = \"pkg/api.py\", qualname = \"clear\", target = \"pkg.store.Store._items\", heuristic = 1, contracts = [\"items\", \"ops\", \"private\"] },\n]\n"
        ),
        "{written}"
    );
}

/// `heki check --baseline base.toml --output-format concise`: its exit code and stderr.
fn check_baseline(p: &Project) -> (i32, String) {
    let (code, stdout, stderr) = p.heki(&[
        "check",
        "--baseline",
        "base.toml",
        "--output-format",
        "concise",
    ]);
    (code, format!("{stdout}{stderr}"))
}

/// A read in a private helper is keyed as the same read made in its caller: by every member its
/// receiver may reach, so a helper whose receiver's union grows reads a new member.
#[test]
fn a_read_through_a_helper_is_keyed_as_the_same_read_in_its_caller() {
    let helper = |types: &str| {
        format!(
            "from pkg.store import Local, Remote\n\n\ndef _items(s: {types}) -> list[str]:\n    return s._items\n\n\n\
             def show(s: {types}) -> list[str]:\n    return _items(s)\n"
        )
    };
    let direct = |types: &str| {
        format!(
            "from pkg.store import Local, Remote\n\n\ndef show(s: {types}) -> list[str]:\n    return s._items\n"
        )
    };
    let p = union_project(
        "reached_helper_read",
        "MUT203",
        "[[tool.heki.read-owners]]\nname = \"guard\"\ntargets = [\"pkg.store.Store._items\"]\nallowed-readers = [\"pkg.store.*\"]\n",
        SUBCLASSES,
        &helper("Local"),
    );
    let local = record(&p);
    assert!(
        local.contains("qualname = \"show\", target = \"pkg.store.Local._items\", heuristic = 1,"),
        "{local}"
    );
    p.write("pkg/api.py", &helper("Local | Remote"));
    let (code, output) = check_baseline(&p);
    assert_eq!(code, 1, "{output}");
    assert!(
        output.contains(
            "baseline entry pkg/api.py::show MUT203 `pkg.store.Local._items|pkg.store.Remote._items` allows 0 site(s), found 1"
        ),
        "{output}"
    );
    let through_helper = record_in(&p, "helper.toml");
    assert!(
        through_helper.contains(
            "qualname = \"show\", target = \"pkg.store.Local._items|pkg.store.Remote._items\", heuristic = 1,"
        ),
        "{through_helper}"
    );
    p.write("pkg/api.py", &direct("Local | Remote"));
    assert_eq!(record_in(&p, "direct.toml"), through_helper);
}

/// Each call of a helper counts its read under the key of the same read made at the call.
#[test]
fn a_helper_called_twice_is_keyed_as_its_read_made_twice() {
    let p = union_project(
        "reached_helper_twice",
        "MUT203",
        "[[tool.heki.read-owners]]\nname = \"guard\"\ntargets = [\"pkg.store.Store._items\"]\nallowed-readers = [\"pkg.store.*\"]\n",
        SUBCLASSES,
        "from pkg.store import Local, Remote\n\n\ndef _items(s: Local | Remote) -> list[str]:\n    return s._items\n\n\n\
         def show(s: Local | Remote) -> tuple[list[str], list[str]]:\n    return _items(s), _items(s)\n",
    );
    let through_helper = record_in(&p, "helper.toml");
    assert!(
        through_helper.contains(
            "qualname = \"show\", target = \"pkg.store.Local._items|pkg.store.Remote._items\", count = 2, heuristic = 2,"
        ),
        "{through_helper}"
    );
    p.write(
        "pkg/api.py",
        "from pkg.store import Local, Remote\n\n\ndef show(s: Local | Remote) -> tuple[list[str], list[str]]:\n    return s._items, s._items\n",
    );
    assert_eq!(record_in(&p, "direct.toml"), through_helper);
}

/// Constructions in a private helper are keyed as the same constructions made in its caller: by
/// the class each constructs, so a helper constructing another subclass of a target is new.
#[test]
fn constructions_through_a_helper_are_keyed_by_the_class_each_constructs() {
    let helper = |second: &str| {
        format!(
            "from pkg.store import Local, Remote, Store\n\n\ndef _pair() -> tuple[Store, Store]:\n    return Local(), {second}()\n\n\n\
             def build() -> tuple[Store, Store]:\n    return _pair()\n"
        )
    };
    let direct = |second: &str| {
        format!(
            "from pkg.store import Local, Remote, Store\n\n\ndef build() -> tuple[Store, Store]:\n    return Local(), {second}()\n"
        )
    };
    let p = union_project(
        "reached_helper_constructions",
        "MUT204",
        "[[tool.heki.call-owners]]\nname = \"guard\"\ntargets = [\"pkg.store.Store\"]\nallowed-callers = [\"pkg.store.*\"]\n",
        SUBCLASSES,
        &helper("Local"),
    );
    let local = record(&p);
    assert!(
        local.contains(
            "qualname = \"build\", target = \"pkg.store.Local\", count = 2, heuristic = 2,"
        ),
        "{local}"
    );
    p.write("pkg/api.py", &helper("Remote"));
    let (code, output) = check_baseline(&p);
    assert_eq!(code, 1, "{output}");
    assert!(
        output.contains(
            "baseline entry pkg/api.py::build MUT204 `pkg.store.Remote` allows 0 site(s), found 1"
        ),
        "{output}"
    );
    let through_helper = record_in(&p, "helper.toml");
    for class in ["Local", "Remote"] {
        assert!(
            through_helper.contains(&format!(
                "qualname = \"build\", target = \"pkg.store.{class}\", heuristic = 1,"
            )),
            "{through_helper}"
        );
    }
    p.write("pkg/api.py", &direct("Remote"));
    assert_eq!(record_in(&p, "direct.toml"), through_helper);
}

/// Two targets of one contract matching a read through a helper name its site alike, so the site
/// counts under one key, as the same reads written in the caller do.
#[test]
fn overlapping_targets_through_a_helper_count_a_site_once() {
    let p = union_project(
        "reached_helper_overlap",
        "MUT203",
        "[[tool.heki.read-owners]]\nname = \"reader\"\ntargets = [\"pkg.store.Store._items\", \"pkg.store.Local._*\"]\nallowed-readers = [\"pkg.store.*\"]\n",
        SUBCLASSES,
        "from pkg.store import Local, Remote\n\n\ndef _items(s: Local | Remote, t: Remote) -> tuple[list[str], list[str]]:\n    return s._items, t._items\n\n\n\
         def show(s: Local | Remote, t: Remote) -> tuple[list[str], list[str]]:\n    return _items(s, t)\n",
    );
    let through_helper = record_in(&p, "helper.toml");
    let entries: Vec<&str> = (through_helper.lines())
        .filter(|line| line.contains("rule_code"))
        .collect();
    assert_eq!(entries.len(), 2, "{through_helper}");
    for target in [
        "pkg.store.Local._items|pkg.store.Remote._items",
        "pkg.store.Remote._items",
    ] {
        assert!(
            through_helper.contains(&format!("target = \"{target}\", heuristic = 1,")),
            "{through_helper}"
        );
    }
    p.write(
        "pkg/api.py",
        "from pkg.store import Local, Remote\n\n\ndef show(s: Local | Remote, t: Remote) -> tuple[list[str], list[str]]:\n    return s._items, t._items\n",
    );
    assert_eq!(record_in(&p, "direct.toml"), through_helper);
}

/// The entries of a baseline without the contracts they name, which are no part of their keys.
fn keys_of(written: &str) -> Vec<&str> {
    (written.lines())
        .filter(|line| line.contains("rule_code"))
        .map(|line| line.split(", contracts = ").next().unwrap())
        .collect()
}

/// A site through a receiver of either of two classes reaches the member of either whichever
/// contract names it: two contracts that name the members apart key and count every site as one
/// contract naming both does, for a write and a read, made directly or in a private helper that
/// also changes a receiver of one class.
#[test]
fn split_and_merged_contracts_key_a_union_site_alike() {
    let store = "class Local:\n    _items: list[str]\n\n\nclass Remote:\n    _items: list[str]\n";
    let header = "from pkg.store import Local, Remote\n\n\n";
    let rows = [
        (
            "MUT201",
            "write-owners",
            "allowed-writers",
            "def clear(s: Local | Remote) -> None:\n    s._items = []\n",
            "qualname = \"clear\", target = \"pkg.store.Local._items|pkg.store.Remote._items\", heuristic = 1",
        ),
        (
            "MUT201",
            "write-owners",
            "allowed-writers",
            "def _touch(s: Local | Remote, l: Local) -> None:\n    s._items = []\n    l._items.append(\"x\")\n\n\n\
             def clear(s: Local | Remote, l: Local) -> None:\n    _touch(s, l)\n",
            "qualname = \"clear\", target = \"pkg.store.Local._items\", heuristic = 1",
        ),
        (
            "MUT203",
            "read-owners",
            "allowed-readers",
            "def show(s: Local | Remote) -> list[str]:\n    return s._items\n",
            "qualname = \"show\", target = \"pkg.store.Local._items|pkg.store.Remote._items\", heuristic = 1",
        ),
        (
            "MUT203",
            "read-owners",
            "allowed-readers",
            "def _items(s: Local | Remote, l: Local) -> tuple[list[str], list[str]]:\n    return s._items, l._items\n\n\n\
             def show(s: Local | Remote, l: Local) -> tuple[list[str], list[str]]:\n    return _items(s, l)\n",
            "qualname = \"show\", target = \"pkg.store.Local._items\", heuristic = 1",
        ),
    ];
    for (i, (code, kind, allowed, api, entry)) in rows.into_iter().enumerate() {
        let contract = |name: &str, targets: &str| {
            format!(
                "[[tool.heki.{kind}]]\nname = \"{name}\"\ntargets = [{targets}]\n{allowed} = [\"pkg.store.*\"]\n\n"
            )
        };
        let split = format!(
            "{}{}",
            contract("local", "\"pkg.store.Local._items\""),
            contract("remote", "\"pkg.store.Remote._items\"")
        );
        let merged = contract(
            "private",
            "\"pkg.store.Local._items\", \"pkg.store.Remote._items\"",
        );
        let api = format!("{header}{api}");
        let p = union_project(
            &format!("reached_split_union_{i}"),
            code,
            &split,
            store,
            &api,
        );
        let from_split = record(&p);
        assert!(from_split.contains(entry), "{from_split}");
        // Each configuration keeps the entries the other wrote.
        p.write("pyproject.toml", &union_config(code, &merged));
        let (code_merged, output) = check_baseline(&p);
        assert_eq!(code_merged, 0, "{output}");
        let from_merged = record(&p);
        assert_eq!(keys_of(&from_merged), keys_of(&from_split), "{from_merged}");
        p.write("pyproject.toml", &union_config(code, &split));
        let (code_split, output) = check_baseline(&p);
        assert_eq!(code_split, 0, "{output}");
    }
}

/// Sites that two contracts of one kind each find behind one call of a helper count apart: `_h1`
/// and `_h2` each change or use `Store` from outside the class, each contract allows one of them,
/// and the call of `_both` stands for both sites, for a write, a read, and a call.
#[test]
fn sites_two_contracts_find_behind_one_call_each_count() {
    let store =
        "class Store:\n    _items: list[str]\n\n    def commit(self) -> None:\n        pass\n";
    let rows = [
        (
            "MUT201",
            "write-owners",
            "allowed-writers",
            "_items",
            "s._items.append(\"a\")",
        ),
        (
            "MUT203",
            "read-owners",
            "allowed-readers",
            "_items",
            "print(s._items)",
        ),
        (
            "MUT204",
            "call-owners",
            "allowed-callers",
            "commit",
            "s.commit()",
        ),
    ];
    for (code, kind, allowed, member, op) in rows {
        let contract = |name: &str, helper: &str| {
            format!(
                "[[tool.heki.{kind}]]\nname = \"{name}\"\ntargets = [\"pkg.store.Store.{member}\"]\n{allowed} = [\"pkg.store.*\", \"pkg.api.{helper}\"]\n\n"
            )
        };
        let api = format!(
            "from pkg.store import Store\n\n\ndef _h1(s: Store) -> None:\n    {op}\n\n\n\
             def _h2(s: Store) -> None:\n    {op}\n\n\n\
             def _both(s: Store) -> None:\n    _h1(s)\n    _h2(s)\n\n\n\
             def clear(s: Store) -> None:\n    _both(s)\n"
        );
        let p = union_project(
            &format!("reached_two_contracts_{code}"),
            code,
            &format!("{}{}", contract("a", "_h1"), contract("b", "_h2")),
            store,
            &api,
        );
        let written = record(&p);
        let entry = format!(
            "{{ rule_code = \"{code}\", path = \"pkg/api.py\", qualname = \"clear\", target = \"pkg.store.Store.{member}\", count = 2, heuristic = 2, contracts = [\"a\", \"b\"] }}"
        );
        assert!(written.contains(&entry), "{written}");
    }
}

/// The writes of one call through an object of unknown class are told apart by the name each
/// writes, whatever contract names them: `vars(obj).update(a=1, b=2)` has an entry for `a` and
/// one for `b`, never one joining them.
#[test]
fn writes_of_one_call_on_an_unknown_object_keep_an_entry_each() {
    let p = union_project(
        "reached_unknown_two_names",
        "MUT205",
        "[[tool.heki.write-owners]]\nname = \"fields\"\ntargets = [\"pkg.store.Store.a\", \"pkg.store.Store.b\"]\nallowed-writers = [\"pkg.store.*\"]\nunresolved = \"report\"\n",
        "class Store:\n    def __init__(self) -> None:\n        self.a = 0\n        self.b = 0\n",
        "def reset(obj) -> None:\n    vars(obj).update(a=1, b=2)\n",
    );
    let written = record(&p);
    assert_eq!(
        keys_of(&written),
        ["a", "b"].map(|name| format!(
            "  {{ rule_code = \"MUT205\", path = \"pkg/api.py\", qualname = \"reset\", target = \"{name}\", heuristic = 1"
        )),
        "{written}"
    );
}

/// The writes of one call through a typed object are an access each: `vars(f).update(_raw=None,
/// _cache=None)` has an entry for each member it writes, whether one contract names both or two
/// contracts name one each.
#[test]
fn writes_of_one_call_on_a_typed_object_keep_an_entry_each() {
    let store = "class Field:\n    def __init__(self) -> None:\n        self._raw = None\n        self._cache = None\n";
    let api = "from pkg.store import Field\n\n\ndef reset(f: Field) -> None:\n    vars(f).update(_raw=None, _cache=None)\n";
    let contract = |name: &str, targets: &str| {
        format!(
            "[[tool.heki.write-owners]]\nname = \"{name}\"\ntargets = [{targets}]\nallowed-writers = [\"pkg.store.*\"]\n\n"
        )
    };
    let merged = contract(
        "fields",
        "\"pkg.store.Field._raw\", \"pkg.store.Field._cache\"",
    );
    let split = format!(
        "{}{}",
        contract("raw", "\"pkg.store.Field._raw\""),
        contract("cache", "\"pkg.store.Field._cache\"")
    );
    let expected = ["_cache", "_raw"].map(|attr| {
        format!(
            "  {{ rule_code = \"MUT201\", path = \"pkg/api.py\", qualname = \"reset\", target = \"pkg.store.Field.{attr}\", heuristic = 1"
        )
    });
    for (i, contracts) in [merged, split].iter().enumerate() {
        let p = union_project(
            &format!("reached_typed_two_names_{i}"),
            "MUT201",
            contracts,
            store,
            api,
        );
        let written = record(&p);
        assert_eq!(keys_of(&written), expected, "{written}");
    }
}
