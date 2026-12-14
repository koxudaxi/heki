//! `heki baseline summary` and the contracts of baseline entries end to end through the real
//! binary: `--update-baseline` and `heki baseline upgrade` write version 8, whose entries of
//! contract rules name their contracts (a contract without `name` by its first target); the
//! summary counts the entries per rule and per contract, exact and heuristic sites apart, from
//! the file alone, and the contracts an older file names by position.
//! A renamed or moved contract never makes an entry regress, a run that keeps an entry keeps its
//! contracts, and a file before version 7 is summarized with the entries that name no contract.

mod common;

use common::Project;
use serde_json::{Value, json};

/// This heki: the workspace shares one version.
const RUNNING: &str = env!("CARGO_PKG_VERSION");

const STORE: &str = "\
class Store:
    def save(self) -> None:
        pass

    def load(self) -> None:
        pass
";

/// `run` calls `Store.save` once and `walk` calls `Store.load` twice (`MUT204`).
const USE: &str = "\
from pkg.store import Store


def run(x: Store):
    x.save()


def walk(x: Store):
    x.load()
    x.load()
";

/// A blocking call in a coroutine: `EFF101`, of no contract.
const IO: &str = "import time\n\n\nasync def handler():\n    time.sleep(1)\n";

/// The `call-owners` contract `saves` on `Store.save`, one without a name on `Store.load`, and
/// `all` on `Store.save`: the call in `run` breaks `saves` and `all`.
const CONTRACTS: &str = "\
[[tool.heki.call-owners]]
name = \"saves\"
targets = [\"pkg.store.Store.save\"]
allowed-callers = [\"pkg.store.*\"]

[[tool.heki.call-owners]]
targets = [\"pkg.store.Store.load\"]
allowed-callers = [\"pkg.store.*\"]

[[tool.heki.call-owners]]
name = \"all\"
targets = [\"pkg.store.Store.save\"]
allowed-callers = [\"pkg.store.*\"]
";

/// A project whose baseline is `base.toml`, with `contracts` after the lint table.
fn project(name: &str, contracts: &str) -> Project {
    let p = Project::new(name);
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nselect = [\"EFF101\", \"MUT204\"]\nfail-on = \"warning\"\n\n{contracts}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/store.py", STORE)
    .write("pkg/use.py", USE)
    .write("pkg/io.py", IO);
    p
}

/// The entries of the baseline `base.toml` of `p`, one line each.
fn entries(p: &Project) -> Vec<String> {
    let text = p.read("base.toml");
    let (_, list) = text.split_once("entries = [\n").expect("an entries list");
    list.lines()
        .take_while(|line| *line != "]")
        .map(|line| line.trim().to_owned())
        .collect()
}

const EFF101_ENTRY: &str = "{ rule_code = \"EFF101\", path = \"pkg/io.py\", qualname = \"handler\", target = \"time.sleep\" },";

/// The `MUT204` entry of `pkg/use.py` in `function`, calling `method`, `count` heuristic sites,
/// with the contracts list `contracts`.
fn call_entry(function: &str, method: &str, count: u32, contracts: &str) -> String {
    let count = match count {
        1 => String::new(),
        n => format!(", count = {n}"),
    };
    let heuristic = count.replace("count", "heuristic");
    let heuristic = if heuristic.is_empty() {
        ", heuristic = 1".to_owned()
    } else {
        heuristic
    };
    format!(
        "{{ rule_code = \"MUT204\", path = \"pkg/use.py\", qualname = \"{function}\", \
         target = \"pkg.store.Store.{method}\"{count}{heuristic}, contracts = {contracts} }},"
    )
}

/// `heki baseline summary <args>` as JSON, with its exit code and stderr.
fn summary_json(p: &Project, args: &[&str]) -> (i32, Value, String) {
    let mut all = vec!["baseline", "summary", "--output-format", "json"];
    all.extend_from_slice(args);
    let (code, out, err) = p.heki(&all);
    let value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}{err}"));
    (code, value, err)
}

/// The counts of a summary row.
fn count(entries: u32, sites: u32, exact: u32, heuristic: u32) -> Value {
    json!({"entries": entries, "sites": sites, "exact": exact, "heuristic": heuristic})
}

/// `count` with the keys of `row` added.
fn row(row: Value, count: Value) -> Value {
    let mut out = count;
    for (key, value) in row.as_object().unwrap() {
        out[key] = value.clone();
    }
    out
}

/// The rule rows of `MUT204` of `count`, and of `EFF101` with one exact site.
fn mut204(count: Value) -> Value {
    row(
        json!({"rule_code": "MUT204", "contract_kind": "call-owners"}),
        count,
    )
}

fn eff101() -> Value {
    row(
        json!({"rule_code": "EFF101", "contract_kind": null}),
        count(1, 1, 1, 0),
    )
}

#[test]
fn entries_name_their_contracts_and_the_summary_counts_them() {
    let p = project("summary_contracts", CONTRACTS);
    let (code, out, err) = p.heki(&["check", "--update-baseline"]);
    assert_eq!(code, 0, "{out}{err}");
    let written = p.read("base.toml");
    assert!(
        written.contains(&format!("\nversion = 8\nwritten-by = \"{RUNNING}\"\n")),
        "{written}"
    );
    // `EFF101` is of no contract.
    assert_eq!(
        entries(&p),
        [
            EFF101_ENTRY.to_owned(),
            call_entry("run", "save", 1, "[\"all\", \"saves\"]"),
            call_entry("walk", "load", 2, "[\"pkg.store.Store.load\"]"),
        ]
    );
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!(code, 0, "{out}{err}");

    // The configured baseline.
    let (code, summary, err) = summary_json(&p, &[]);
    assert_eq!((code, err.as_str()), (0, ""));
    let mut expected = json!({
        "version": 2,
        "baseline": "base.toml",
        "baseline_version": 7,
        "written_by": RUNNING,
        "total": count(3, 4, 1, 3),
        "rules": [eff101(), mut204(count(2, 3, 0, 3))],
        "contracts": [
            row(json!({"kind": "call-owners", "name": "all", "rules": [mut204(count(1, 1, 0, 1))]}), count(1, 1, 0, 1)),
            row(json!({"kind": "call-owners", "name": "pkg.store.Store.load", "rules": [mut204(count(1, 2, 0, 2))]}), count(1, 2, 0, 2)),
            row(json!({"kind": "call-owners", "name": "saves", "rules": [mut204(count(1, 1, 0, 1))]}), count(1, 1, 0, 1)),
        ],
    });
    assert_eq!(summary, expected);
    // A file named on the command line.
    let (code, summary, _) = summary_json(&p, &["base.toml"]);
    assert_eq!(code, 0);
    assert_eq!(summary, expected);

    let (code, out, err) = p.heki(&["baseline", "summary"]);
    assert_eq!((code, err.as_str()), (0, ""));
    let text = format!(
        "Ratchet baseline base.toml (version 8, written by heki {RUNNING}): 3 entry(ies), 4 site(s), 1 exact, 3 heuristic\n\
         \n\
         Rule                                 Entries  Sites  Exact  Heuristic\n\
         EFF101  async-blocking-call                1      1      1          0\n\
         MUT204  call-owner-violation               2      3      0          3\n\
         \n\
         Contract                             Entries  Sites  Exact  Heuristic\n\
         call-owners  `all`                         1      1      0          1\n\
         call-owners  `pkg.store.Store.load`        1      2      0          2\n\
         call-owners  `saves`                       1      1      0          1\n"
    );
    assert_eq!(out, text);
    let (_, colored, _) = p.heki(&["baseline", "summary", "--color", "always"]);
    for styled in [
        "\x1b[1mRatchet baseline base.toml (version 8",
        "\n\x1b[1mRule\x1b[0m  ",
        "\n\x1b[1m\x1b[31mEFF101\x1b[0m  async-blocking-call ",
        "\n\x1b[1mContract\x1b[0m  ",
    ] {
        assert!(colored.contains(styled), "{styled:?} in\n{colored}");
    }
    assert_eq!(common::uncolored(&colored), text);
    let json = [
        "baseline",
        "summary",
        "--output-format",
        "json",
        "--color",
        "always",
    ];
    assert!(!p.heki(&json).1.contains('\x1b'));

    // The JSON of a hand-written entry that is exact, and of one an older heki wrote for a
    // contract without a name, by its position. Names sort before positions.
    p.write(
        "hand.toml",
        &format!(
            "version = 7\nentries = [\n  {}\n  {}\n  {}\n]\n",
            EFF101_ENTRY,
            call_entry("run", "save", 2, "[\"saves\"]").replace(", heuristic = 2", ""),
            call_entry("walk", "load", 2, "[2]"),
        ),
    );
    let (code, summary, _) = summary_json(&p, &["hand.toml"]);
    assert_eq!(code, 0);
    expected = json!({
        "version": 2,
        "baseline": "hand.toml",
        "baseline_version": 7,
        "total": count(3, 5, 3, 2),
        "rules": [eff101(), mut204(count(2, 4, 2, 2))],
        "contracts": [
            row(json!({"kind": "call-owners", "name": "saves", "rules": [mut204(count(1, 2, 2, 0))]}), count(1, 2, 2, 0)),
            row(json!({"kind": "call-owners", "position": 2, "rules": [mut204(count(1, 2, 0, 2))]}), count(1, 2, 0, 2)),
        ],
    });
    assert_eq!(summary, expected);
    let (_, out, _) = p.heki(&["baseline", "summary", "hand.toml"]);
    assert!(out.contains("\ncall-owners  at position 2 "), "{out}");
}

#[test]
fn a_renamed_or_moved_contract_keeps_its_entries_and_the_next_write_names_it() {
    let p = project("summary_rename", CONTRACTS);
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    // `saves` renamed, and the contract without a name moved to the front.
    let moved = "\
[[tool.heki.call-owners]]
targets = [\"pkg.store.Store.load\"]
allowed-callers = [\"pkg.store.*\"]

[[tool.heki.call-owners]]
name = \"writes\"
targets = [\"pkg.store.Store.save\"]
allowed-callers = [\"pkg.store.*\"]
";
    p.write(
        "pyproject.toml",
        &p.read("pyproject.toml").replace(CONTRACTS, moved),
    );
    let (code, out, err) = p.heki(&["check"]);
    assert_eq!(code, 0, "no entry regresses:\n{out}{err}");
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    assert_eq!(
        entries(&p),
        [
            EFF101_ENTRY.to_owned(),
            call_entry("run", "save", 1, "[\"writes\"]"),
            call_entry("walk", "load", 2, "[\"pkg.store.Store.load\"]"),
        ]
    );
}

#[test]
fn a_run_that_keeps_an_entry_keeps_its_contracts() {
    let p = project("summary_kept", CONTRACTS);
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    let before = entries(&p);
    // A run of `EFF101` alone decides none of the `MUT204` entries.
    let (code, out, err) = p.heki(&["check", "--select", "EFF101", "--update-baseline"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(entries(&p), before);
    // A run over another directory covers none of the entries' files.
    p.write("other/__init__.py", "")
        .write("other/x.py", "x = 1\n");
    let (code, out, err) = p.heki(&["check", "other", "--update-baseline"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(entries(&p), before);
}

#[test]
fn a_contract_kept_out_of_the_baseline_is_named_by_no_entry() {
    let never = CONTRACTS.replacen(
        "name = \"all\"\n",
        "name = \"all\"\nbaseline = \"never\"\n",
        1,
    );
    let p = project("summary_never", &never);
    let (code, out, err) = p.heki(&["check", "--update-baseline"]);
    assert_eq!(code, 0, "{out}{err}");
    // The call in `run` breaks `all`, which a baseline never holds: no entry records it.
    assert_eq!(
        entries(&p),
        [
            EFF101_ENTRY.to_owned(),
            call_entry("walk", "load", 2, "[\"pkg.store.Store.load\"]"),
        ]
    );
}

/// A version 6 baseline of the reports of `project`, which names no contract.
const V6: &str = "\
version = 6
written-by = \"0.0.1\"
entries = [
  { rule_code = \"EFF101\", path = \"pkg/io.py\", qualname = \"handler\", target = \"time.sleep\" },
  { rule_code = \"MUT204\", path = \"pkg/use.py\", qualname = \"run\", target = \"pkg.store.Store.save\", heuristic = 1 },
  { rule_code = \"MUT204\", path = \"pkg/use.py\", qualname = \"walk\", target = \"pkg.store.Store.load\", count = 2, heuristic = 2 },
]
";

#[test]
fn an_older_baseline_is_summarized_and_its_upgrade_names_the_contracts() {
    let p = project("summary_v6", CONTRACTS);
    p.write("base.toml", V6);
    let (code, summary, err) = summary_json(&p, &[]);
    assert_eq!(code, 0);
    assert_eq!(
        summary["contracts"],
        json!([row(
            json!({"kind": "call-owners", "rules": [mut204(count(2, 3, 0, 3))]}),
            count(2, 3, 0, 3)
        )])
    );
    assert_eq!(summary["written_by"], json!("0.0.1"));
    assert_eq!(summary["baseline_version"], json!(6));
    assert!(
        err.contains("note: 2 entry(ies) of contract rules name no contract: `heki check --update-baseline` over the whole project names them\n"),
        "{err}"
    );
    let (_, out, _) = p.heki(&["baseline", "summary"]);
    assert!(
        out.ends_with("call-owners  no contract named        2      3      0          3\n"),
        "{out}"
    );

    let (code, out, err) = p.heki(&["baseline", "upgrade"]);
    assert_eq!(code, 0, "{out}{err}");
    let written = p.read("base.toml");
    assert!(
        written.starts_with(&format!(
            "# heki Ratchet baseline: counts may only shrink (`heki check --update-baseline`).\nversion = 8\nwritten-by = \"{RUNNING}\"\n"
        )),
        "{written}"
    );
    assert_eq!(
        entries(&p),
        [
            EFF101_ENTRY.to_owned(),
            call_entry("run", "save", 1, "[\"all\", \"saves\"]"),
            call_entry("walk", "load", 2, "[\"pkg.store.Store.load\"]"),
        ]
    );
    let (code, summary, err) = summary_json(&p, &[]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(summary["contracts"].as_array().unwrap().len(), 3);

    // `--update-baseline` rewrites a version 6 file as version 8 too.
    p.write("base.toml", &V6.replace("0.0.1", RUNNING));
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    assert!(p.read("base.toml").contains("\nversion = 8\n"));
    assert_eq!(
        entries(&p)[2],
        call_entry("walk", "load", 2, "[\"pkg.store.Store.load\"]")
    );

    // A version 3 file keeps its layout on `--update-baseline`: the upgrade names the contracts.
    p.write(
        "base.toml",
        "version = 3\n\n[[entries]]\npath = \"pkg/use.py\"\nqualname = \"run\"\nrule_code = \"MUT204\"\n\
         target = \"pkg.store.Store.save\"\ncount = 1\nheuristic = 1\n",
    );
    let (code, _, err) = p.heki(&["baseline", "summary"]);
    assert_eq!(code, 0);
    assert!(
        err.contains("note: 1 entry(ies) of contract rules name no contract: `heki baseline upgrade` rewrites the file as version 8, which names them\n"),
        "{err}"
    );
}

#[test]
fn a_summary_without_contracts_lists_the_rules() {
    let p = project("summary_plain", "");
    assert_eq!(p.heki(&["check", "--update-baseline"]).0, 0);
    assert_eq!(entries(&p), [EFF101_ENTRY]);
    let (code, summary, err) = summary_json(&p, &[]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(summary["rules"], json!([eff101()]));
    assert_eq!(summary["contracts"], json!([]));
    let (code, out, _) = p.heki(&["baseline", "summary"]);
    assert_eq!(code, 0);
    assert!(!out.contains("Contract"), "{out}");
    // An empty baseline has no tables.
    p.write("empty.toml", "version = 7\nentries = []\n");
    let (code, out, _) = p.heki(&["baseline", "summary", "empty.toml"]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        "Ratchet baseline empty.toml (version 7): 0 entry(ies), 0 site(s), 0 exact, 0 heuristic\n"
    );
}

#[test]
fn the_summary_refuses_what_it_cannot_count() {
    let p = project("summary_errors", CONTRACTS);
    // Version 2 does not record the heuristic sites.
    p.write(
        "base.toml",
        "version = 2\n\n[[entries]]\npath = \"pkg/io.py\"\nqualname = \"handler\"\nrule_code = \"EFF101\"\ntarget = \"time.sleep\"\ncount = 1\n",
    );
    let (code, out, err) = p.heki(&["baseline", "summary"]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(
        err.contains(
            "baseline `base.toml` has version 2, which does not record how many sites are heuristic"
        ),
        "{err}"
    );
    assert!(
        err.contains("rewrite it once with `heki baseline upgrade`, which writes version 8"),
        "{err}"
    );
    let (code, error, _) = summary_json(&p, &[]);
    assert_eq!(code, 2);
    assert!(error["error"]["message"].is_string(), "{error}");

    // Contracts in a file before version 7.
    p.write(
        "base.toml",
        &V6.replace(
            ", heuristic = 1 }",
            ", heuristic = 1, contracts = [\"saves\"] }",
        ),
    );
    let (code, _, err) = p.heki(&["baseline", "summary"]);
    assert_eq!(code, 2);
    assert!(
        err.contains("the baseline names the contracts of pkg/use.py::run MUT204 `pkg.store.Store.save`, which version 6 does not"),
        "{err}"
    );
    assert!(
        err.contains("set `version = 7`, or remove `contracts`"),
        "{err}"
    );

    // No baseline named, and none configured.
    let plain = Project::new("summary_unnamed");
    plain.write("a.py", "x = 1\n");
    let (code, _, err) = plain.heki(&["baseline", "summary"]);
    assert_eq!(code, 2);
    assert!(err.contains("no baseline to summarize"), "{err}");
}

#[test]
fn the_rule_metadata_names_the_contract_kind() {
    let p = Project::new("summary_rule_kind");
    let kind = |code: &str| {
        let (code_, out, _) = p.heki(&["rule", code, "--output-format", "json"]);
        assert_eq!(code_, 0);
        serde_json::from_str::<Value>(&out).unwrap()["contract_kind"].clone()
    };
    for (code, expected) in [
        ("MUT201", json!("write-owners")),
        ("MUT207", json!("call-owners")),
        ("EFF201", json!("effect-boundaries")),
        ("IMP202", json!("import-boundaries")),
        ("EFF101", json!(null)),
    ] {
        assert_eq!(kind(code), expected, "{code}");
    }
}

/// Two `write-owners` contracts that report the writes heki cannot tie to a class, and a write of
/// a name computed at run time on an object of unknown class (`MUT205`, target `*`), which may
/// be of either.
const ANY_CONTRACTS: &str = "\
[[tool.heki.write-owners]]
name = \"fields\"
targets = [\"pkg.model.Model.fields\"]
allowed-writers = [\"pkg.model\"]
unresolved = \"report\"

[[tool.heki.write-owners]]
name = \"meta\"
targets = [\"pkg.model.Model.meta\"]
allowed-writers = [\"pkg.model\"]
unresolved = \"report\"
";

const MODEL: &str = "\
class Model:
    def __init__(self) -> None:
        self.fields = []
        self.meta = {}
";

const ANY_ENTRY: &str = "{ rule_code = \"MUT205\", path = \"pkg/put.py\", qualname = \"put\", target = \"*\", heuristic = 1 },";

/// An entry whose target is `*` may be of any contract of its kind and names none, so adding or
/// renaming a contract never rewrites it. An entry an older heki wrote with the list still
/// matches its report, the summary counts it in the row of any contract like the others, and
/// the next write leaves the list out.
#[test]
fn an_entry_of_any_contract_names_none_and_an_old_list_still_matches() {
    let p = Project::new("baseline_any_contract");
    p.write(
        "pyproject.toml",
        &format!(
            "[project]\nname = \"t\"\n\n[tool.heki]\nbaseline = \"base.toml\"\n\n\
             [tool.heki.lint]\nfail-on = \"warning\"\n\n{ANY_CONTRACTS}"
        ),
    )
    .write("pkg/__init__.py", "")
    .write("pkg/model.py", MODEL)
    .write(
        "pkg/put.py",
        "def put(target, name, value):\n    setattr(target, name, value)\n",
    );
    let (code, _, err) = p.heki(&["check", "--no-cache", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(entries(&p), [ANY_ENTRY]);

    let any = json!([row(
        json!({"kind": "write-owners", "any_contract": true, "rules": [row(
            json!({"rule_code": "MUT205", "contract_kind": "write-owners"}),
            count(1, 1, 0, 1),
        )]}),
        count(1, 1, 0, 1),
    )]);
    let (code, summary, err) = summary_json(&p, &[]);
    assert_eq!(code, 0);
    assert_eq!(summary["contracts"], any);
    // Its entries name no contract, and none is missing: no note.
    assert!(err.is_empty(), "{err}");
    let (_, text, _) = p.heki(&["baseline", "summary", "--color", "never"]);
    assert!(
        text.contains("\nwrite-owners  any contract              1      1      0          1\n"),
        "{text}"
    );

    // The entry as 0.27.0 wrote it, with the contracts its report was of.
    let old = ANY_ENTRY.replace(" },", ", contracts = [\"fields\", \"meta\"] },");
    p.write(
        "base.toml",
        &format!("version = 7\nwritten-by = \"0.27.0\"\nentries = [\n  {old}\n]\n"),
    );
    let (code, out, err) = p.heki(&["check", "--no-cache"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        err.contains("no reports besides the 1 recorded in base.toml"),
        "{err}"
    );
    let (_, summary, _) = summary_json(&p, &[]);
    assert_eq!(summary["contracts"], any);
    let (code, _, err) = p.heki(&["check", "--no-cache", "--update-baseline"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(entries(&p), [ANY_ENTRY]);
}
